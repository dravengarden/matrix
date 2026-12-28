import { expect, test } from "bun:test";
import { carryDrafts, earlierTexts, operationOf } from "./earlierText.ts";

const OLD = "matrix:joined-draft:n-a";
const NEW = "matrix:composer-draft:n-a";
const draft = (text: string): string => JSON.stringify({ text, attachments: [] });
/** A device with a limit on all its names and values, as in a browser. */
function device(rows: Record<string, string>, spare = Infinity) {
  const values = new Map(Object.entries(rows));
  const size = (): number => [...values].reduce((sum, [key, value]) => sum + key.length + value.length, 0);
  const at = { limit: size() + spare };
  const store = {
    get length() { return values.size; },
    key: (i: number) => [...values.keys()][i] ?? null,
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      const before = values.get(key);
      const grown = value.length - (before === undefined ? -key.length : before.length);
      if (grown > 0 && size() + grown > at.limit) throw new DOMException("full", "QuotaExceededError");
      values.set(key, value);
    },
    removeItem: (key: string) => void values.delete(key),
  };
  return { store, values, at };
}

test("an earlier text moves to a place nobody wrote to", () => {
  const { store, values } = device({ [OLD]: draft("old") });
  carryDrafts(store);
  expect(values).toEqual(new Map([[NEW, draft("old")]]));
});

test("a newer text wins, and the earlier one stays and is shown", () => {
  for (const place of [NEW, "cowboy:composer-draft:n-a"]) {
    const { store, values } = device({ [OLD]: draft("old"), [place]: draft("new") });
    carryDrafts(store);
    expect(values.get(place)).toBe(draft("new"));
    expect(earlierTexts(store)).toMatchObject([{ session: "n-a", text: "old" }]);
    // Sent or emptied since: the place was written to.
    values.delete(place);
    carryDrafts(store);
    expect(values.has(NEW)).toBe(false);
    expect(earlierTexts(store)).toMatchObject([{ text: "old" }]);
  }
});

for (const [name, spare] of [["full", 0], ["partly free", 8192]] as const)
  test("a " + name + " device keeps the earlier text for good", () => {
    const old = draft("o".repeat(32768));
    const { store, values, at } = device({ [OLD]: old }, spare);
    carryDrafts(store);
    expect(values.has(NEW)).toBe(false);
    expect(earlierTexts(store)[0]?.text.length).toBe(32768);
    at.limit = Infinity;
    store.setItem(NEW, draft("short"));
    carryDrafts(store);
    carryDrafts(store);
    expect(values.get(NEW)).toBe(draft("short"));
    expect(earlierTexts(store)).toMatchObject([{ text: "o".repeat(32768) }]);
  });

test("equal, empty and unreadable texts", () => {
  const { store, values } = device({
    [OLD]: draft("same"), [NEW]: draft("same"),
    "matrix:joined-draft:n-b": draft(""), "matrix:joined-draft:n-c": "{",
  });
  carryDrafts(store);
  expect(earlierTexts(store)).toEqual([]);
  expect([...values.keys()]).toEqual([NEW, "matrix:joined-draft:n-c"]);
});

test("one draft for one text, with what it carries", async () => {
  const block = { type: "image", data: "AA==", mimeType: "image/png" };
  const picture = "![a](matrix-att:1)";
  const { store } = device({
    [OLD]: JSON.stringify({ text: "x " + picture, attachments: [{ id: "1", block }] }),
    [NEW]: draft("new"),
    "matrix:joined-draft:n-b": JSON.stringify({ text: "y" + picture, attachments: [], attachmentsInDatabase: true }),
    "matrix:composer-draft:n-b": draft("new"),
  });
  const before = await Promise.all(earlierTexts(store).map(operationOf));
  carryDrafts(store);
  const rows = earlierTexts(store);
  expect(rows).toMatchObject([{ text: "x " + picture, content: [block] }, { text: "y", content: [] }]);
  expect(await Promise.all(rows.map(operationOf))).toEqual(before);
  expect(new Set(before).size).toBe(2);
});

test("a moved text that cannot be removed is no draft and never returns", () => {
  const { store, values } = device({ [OLD]: draft("old") });
  const stuck = { ...store, get length() { return values.size; }, removeItem: () => { throw new Error("removal"); } };
  carryDrafts(stuck);
  expect(values.get(NEW)).toBe(draft("old"));
  expect(earlierTexts(stuck)).toEqual([]);
  // Sent since.
  values.delete(NEW);
  carryDrafts(stuck);
  expect(values.has(NEW)).toBe(false);
  expect(earlierTexts(stuck)).toEqual([]);
});

test("a move that has not ended is no draft", () => {
  const { store } = device({ [OLD]: draft("old"), [NEW]: draft("old") });
  expect(earlierTexts(store)).toEqual([]);
});
