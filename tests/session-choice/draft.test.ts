// Load module-level test registrations before evaluating separate page instances.
import "../../web/src/draftStore.ts";
import assert from "node:assert/strict";
import { test } from "bun:test";

test("typing while pictures are still loading keeps them through a second reload", async () => {
  const session = "n-pictures";
  const text = "see ![a](cowboy-att:a) and ![b](cowboy-att:b)";
  const attachments = ["a", "b"].map((id) => ({
    id,
    name: id + ".png",
    mimeType: "image/png",
    isImage: true,
    block: { type: "image", data: btoa(id), mimeType: "image/png" },
  }));
  const records = new Map<string, string>();
  const old = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    value: {
      get length() {
        return records.size;
      },
      key: (n: number) => [...records.keys()][n] ?? null,
      getItem: (key: string) => records.get(key) ?? null,
      setItem: (key: string, value: string) => records.set(key, value),
      removeItem: (key: string) => records.delete(key),
    },
  });
  const open = async (page: number): Promise<typeof import("../../web/src/draftStore.ts")> =>
    import(`../../web/src/draftStore.ts?reload=${page}`);
  try {
    records.set(
      "matrix:composer-draft:" + session,
      JSON.stringify({ text, attachments: [], attachmentsInDatabase: true }),
    );
    const editing = await open(1);
    editing.attachDraftDatabase({
      cacheSessions: () => new Promise(() => {}),
      cache: () => {
        throw Error("page closed before the pictures loaded");
      },
    });
    const changed = editing.getDraft(session).text + " updated";
    editing.setDraft(session, { text: changed, attachments: [] });
    editing.draftsDurable();
    const reopened = await open(2);
    reopened.attachDraftDatabase({
      cacheSessions: async () => [session],
      cache: () => ({
        load: async () => JSON.parse(JSON.stringify({ text, attachments, savedAt: 1 })),
        save: async () => {},
        update: async () => {},
        discard: async () => {},
      }),
    });
    await new Promise((resolve) => setTimeout(resolve, 0));
    assert.deepEqual(reopened.getDraft(session), { text: changed, attachments });
  } finally {
    if (old) Object.defineProperty(globalThis, "localStorage", old);
    else Reflect.deleteProperty(globalThis, "localStorage");
  }
});
