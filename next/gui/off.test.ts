import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";
import { expect, test } from "bun:test";
import { Saved } from "./shelf.ts";
import { carryDrafts, validDataset, deviceDataset, deviceRows } from "./off.ts";
import { Both } from "./both.ts";
import type { Json } from "./wire.ts";

const descriptor = {
  schema: "dravengarden.cowboy.product-sync-dataset/v1",
  user_id: "u",
  dataset_id: "dataset-" + "a".repeat(64),
  database_version: 2,
  outbox_contract: "atomic-delta-v1",
};
function device() {
  const values = new Map<string, string>();
  const storage = {
    get length() {
      return values.size;
    },
    key: (i: number) => [...values.keys()][i] ?? null,
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (k: string, v: string) => {
      values.set(k, v);
    },
  };
  storage.setItem('matrix.boot.["u","/api/sync/dataset"]', JSON.stringify(descriptor));
  const open = () =>
    new Saved(storage, JSON.stringify([descriptor.user_id, descriptor.dataset_id]));
  open().save("person", "p");
  open().write("old", [
    { id: "sess-a", title: "one" },
    { id: "sess-b", title: "two" },
  ]);
  open().write("new", [{ id: "n-c" }]);
  storage.setItem("matrix:joined-draft:n-c", "typed");
  storage.setItem("matrix:composer-draft:n-c", "more");
  storage.setItem("matrix.submit." + JSON.stringify(["n-c", "op"]), "uncertain");
  return { values, storage, open };
}
test("joined to old off to joined keeps the dataset, both shelves, drafts and unsent operations", async () => {
  const { storage, values, open } = device();
  const before = [...values];
  expect(await deviceDataset(storage, "p")).toEqual(descriptor);
  const rows: Json[] = [];
  const only = new Both(open(), (m) => rows.push(m));
  only.deviceOnly(deviceRows(open().read("old") ?? []));
  only.receive("new", { type: "sessions", sessions: [{ id: "n-c" }] });
  only.receive("new", { type: "bootstrap_complete" });
  expect(rows[0]?.["sessions"]).toMatchObject([
    { id: "sess-a", title: "Device copy · one" },
    { id: "sess-b" },
    { id: "n-c" },
  ]);
  expect(only.up.has("old")).toBe(false);
  expect([...values]).toEqual(before);
  const back = new Both(open(), (m) => rows.push(m));
  back.missing("new");
  back.receive("old", { type: "sessions", sessions: open().read("old") });
  back.receive("old", { type: "bootstrap_complete" });
  expect(rows[2]?.["sessions"]).toMatchObject([
    { id: "sess-a", title: "one" },
    { id: "sess-b" },
    { id: "n-c" },
  ]);
  expect([...values]).toEqual(before);
  expect(await deviceDataset(storage, "other")).not.toEqual(descriptor);
});
test("a stored dataset must belong to the current principal and match the GUI schema", () => {
  expect(validDataset(descriptor, "u")).toBe(true);
  expect(validDataset(descriptor, "other")).toBe(false);
  for (const change of [
    { database_version: 1 },
    { schema: "old" },
    { dataset_id: "broken" },
    { outbox_contract: "old" },
  ]) {
    expect(validDataset({ ...descriptor, ...change }, "u")).toBe(false);
  }
});
test("nothing of the page asks for an archive", async () => {
  const build = await Bun.build({
    entrypoints: [import.meta.dir + "/install.ts"],
    target: "browser",
  });
  expect(build.success).toBe(true);
  const worker = await Bun.file(import.meta.dir + "/off-worker.js").text();
  for (const text of [worker, ...(await Promise.all(build.outputs.map((file) => file.text())))])
    expect(text).not.toContain("/v1/archive");
});
test("the retired worker answers a picture itself", () => {
  let receive: (event: unknown) => void = () => undefined;
  const self = {
    location: { origin: "https://fixture.invalid" },
    addEventListener: (_: string, listener: typeof receive) => {
      receive = listener;
    },
  };
  runInNewContext(readFileSync(new URL("off-worker.js", import.meta.url), "utf8"), {
    self,
    URL,
    Response,
  });
  const replies: number[] = [];
  receive({
    request: new Request("https://fixture.invalid/api/artifacts/" + "a".repeat(64) + ".png"),
    respondWith: (reply: Response) => replies.push(reply.status),
    stopImmediatePropagation: () => undefined,
  });
  expect(replies).toEqual([410]);
});

test("text typed in an earlier release moves to where the page of today reads it", () => {
  const { storage, values } = device();
  let full = true;
  const store = {
    get length() { return values.size; },
    key: storage.key,
    getItem: storage.getItem,
    setItem: (key: string, value: string) => {
      if (full) throw new Error("quota");
      storage.setItem(key, value);
    },
    removeItem: (key: string) => void values.delete(key),
  };
  storage.setItem("matrix:joined-draft:n-d", "other");
  carryDrafts(store);
  expect(values.get("matrix:joined-draft:n-c")).toBe("typed");
  full = false;
  carryDrafts(store);
  carryDrafts(store);
  expect(values.get("matrix:composer-draft:n-c")).toBe("typed");
  expect(values.get("matrix:composer-draft:n-d")).toBe("other");
  expect([...values.keys()].some((key) => key.startsWith("matrix:joined-draft:"))).toBe(false);
});
