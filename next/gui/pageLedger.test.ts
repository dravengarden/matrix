import { expect, test } from "bun:test";
import { endCopies, PageLedger, remains } from "./pageLedger.ts";
import { Saved } from "./shelf.ts";
import type { Json } from "./wire.ts";

const A = "a".repeat(24), B = "b".repeat(24);
function device() {
  const map = new Map<string, string>();
  const saved = new Saved({ getItem: k => map.get(k) ?? null, setItem: (k, v) => void map.set(k, v) }, "me");
  const tab = () => {
    let anew = 0;
    const page = new PageLedger(() => saved, () => { anew++; });
    page.open("me");
    return { page, anew: () => anew };
  };
  return { saved, tab };
}
const row = (id: string, mark?: string): Json => ({ id, title: id, ...((mark != null && mark !== "") ? { matrix_ledger: mark } : {}) });

test("the same ledger never disturbs the page", () => {
  const { tab } = device();
  const first = tab();
  expect(first.page.learn(A)).toBe(true);
  first.page.shelf.write("new", [row("n-a", A)]);
  expect(first.page.learn(A)).toBe(true);
  // Opened again, also without a network.
  const again = tab();
  expect(again.page.mark).toBe(A);
  expect(again.page.shelf.read("new")).toHaveLength(1);
  expect(again.page.learn(A)).toBe(true);
  again.page.check();
  expect([first.anew(), again.anew()]).toEqual([0, 0]);
});

test("another ledger takes nothing over and starts the page anew, in every tab", () => {
  const { saved, tab } = device();
  const one = tab();
  one.page.learn(A);
  one.page.shelf.write("new", [row("n-a", A)]);
  const two = tab();
  expect(one.page.learn(B)).toBe(false);
  expect([one.page.left, one.page.mark, one.anew()]).toEqual([true, A, 1]);
  // Until the page is gone nothing gets in, not even a second answer.
  expect(one.page.learn(B)).toBe(false);
  expect(one.page.learn(A)).toBe(false);
  expect(one.page.owns("n-a", A)).toBe(false);
  one.page.shelf.write("new", [row("n-late", A)]);
  expect(one.anew()).toBe(1);
  expect(saved.read("new")).toEqual([]);
  // The other tab still writes, then hears of it.
  two.page.shelf.write("new", [row("n-a", A)]);
  const next = tab();
  expect(next.page.mark).toBe(B);
  expect(next.page.shelf.read("new")).toEqual([]);
  expect(next.page.owns("n-a", A)).toBe(false);
  expect(next.page.owns("n-a", B)).toBe(true);
  two.page.check();
  expect([two.page.left, two.anew(), next.anew()]).toEqual([true, 1, 0]);
  expect(next.page.learn(B)).toBe(true);
});

test("copies without a mark are shown, but belong to no known ledger", () => {
  for (const copied of ["list", "transcript"]) {
    const { saved, tab } = device();
    if (copied === "list") saved.write("new", [row("n-a")]);
    const { page, anew } = tab();
    if (copied === "transcript") expect(page.owns("n-a", undefined)).toBe(true);
    else expect(page.shelf.read("new")).toHaveLength(1);
    expect(page.mark).toBeUndefined();
    expect(page.learn(A)).toBe(false);
    expect(anew()).toBe(1);
    expect(tab().page.learn(A)).toBe(true);
  }
});

test("only what the person wrote stays of the page's database", () => {
  const text = { id: "t", client: "c", name: "submitPrompt", args: { row: { text: "mine" } } };
  const queue = (pending: unknown[]) => ({ base: { version: 9, value: { queue: [1], drafts: [2], inFlight: [3] } }, pending });
  for (const gone of ["tail", "tail:older:tail"]) expect(remains("session:n-a:" + gone, {})).toBeUndefined();
  expect(remains("session:n-a:queue", queue([]))).toBeUndefined();
  expect(remains("session:n-a:queue", queue([text]))).toEqual({
    base: { version: 0, value: { queue: [], drafts: [], inFlight: [] } }, pending: [text] });
  for (const kept of ["session:n-a:draft", "session:n-a:edits", "session:n-a:delivery", "session:old:tail", "session:old:queue",
    "document:d:entry", "service:editor-plugins"]) expect(remains(kept, "kept")).toBe("kept");
  for (const gone of ["title", "order", "folders", "workspace-order", "machines", "drafts"]) expect(remains("service:" + gone, {})).toBeUndefined();
  expect(remains("service:sessions", { receivedAt: 1, sessions: [row("n-a"), row("old")] })).toEqual({ receivedAt: 1, sessions: [row("old")] });
});

test("after a sign-out nothing of the service stays, and the unsent texts do", () => {
  const queue = { base: { version: 9, value: { queue: [1], drafts: [], inFlight: [] } }, pending: [{ id: "t" }] };
  for (const gone of ["service:sessions", "service:title", "service:tails", "session:n-a:tail", "session:n-a:older", "session:n-a:tail:older:tail", "session:old:tail", "session:old:tail:older:tail"]) expect(remains(gone, {}, "out")).toBeUndefined();
  expect(remains("document:d:entry", { base: {}, pending: [] }, "out")).toBeUndefined();
  expect(remains("session:old:queue", queue, "out")).toMatchObject({ base: { version: 0 }, pending: [{ id: "t" }] });
  // `delivery` names the texts that must not go out by themselves.
  for (const kept of ["session:n-a:draft", "session:n-a:delivery"]) expect(remains(kept, "kept", "out")).toBe("kept");
});

test("a change of the list waits for the same person, and goes when somebody else signs in", () => {
  const pending = [{ id: "c", client: "d", name: "reorder", args: {} }];
  for (const [id, empty] of [["title", {}], ["order", []], ["workspace-order", []], ["folders", { folders: [], placement: {} }]] as const) {
    const changed = { base: { version: 9, value: { told: 1 } }, pending };
    expect(remains("service:" + id, changed, "out")).toEqual({ base: { version: 0, value: empty }, pending });
    expect(remains("service:" + id, { ...changed, pending: [] }, "out")).toBeUndefined();
    expect(remains("service:" + id, changed, "other")).toBeUndefined();
  }
});

test("who signed in instead decides, and a later sign-out does not change it back", () => {
  const kept = new Map<string, string>();
  const store = (name: string) => `matrix.joined."[\\"u\\",\\"${name}\\"]".`;
  const storage: Storage = new Proxy({
    length: 0, key: () => null, clear: () => undefined,
    getItem: (key: string) => kept.get(key) ?? null,
    setItem: (key: string, value: string) => { kept.set(key, value); },
    removeItem: (key: string) => { kept.delete(key); },
  }, { ownKeys: () => [...kept.keys()], getOwnPropertyDescriptor: () => ({ enumerable: true, configurable: true }) });
  const mark = () => kept.get(store("a") + "ledger-drop");
  const open = globalThis.indexedDB;
  const install = (value: unknown) => Object.defineProperty(globalThis, "indexedDB", { configurable: true, writable: true, value });
  install({ open: () => ({}) });
  try {
    kept.set(store("a") + "person", "first");
    endCopies("first", storage);
    expect(mark()).toBe("out");
    endCopies("second", storage);
    expect(mark()).toBe("other");
    endCopies(undefined, storage);
    expect(mark()).toBe("other");
  } finally { install(open); }
});
