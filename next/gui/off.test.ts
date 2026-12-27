import { expect, test } from "bun:test";
import { Saved } from "./shelf.ts";
import { validDataset, deviceDataset, Archive } from "./off.ts";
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
  const archive = new Archive();
  await archive.load(async () => new Response(null, { status: 404 }));
  const only = new Both(open(), (m) => rows.push(m));
  only.archive(archive.rows(open().read("old") ?? []));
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
test("R11 keeps missing rows, refuses writes and rejects mixed envelopes", async () => {
  const a = new Archive();
  const seen: string[] = [];
  const call = async (path: string) => {
    seen.push(path);
    return Response.json(
      path === "/v1/archive"
        ? { sessions: [{ id: "sess-a", title: "stored" }, { id: "sess-x" }] }
        : {
            first: 1,
            last: 3,
            events: [{ seq: 2, session_id: path.includes("before") ? "n-c" : "sess-a" }],
          },
    );
  };
  await a.load(call);
  expect(a.rows(device().open().read("old") ?? [])).toMatchObject([
    { id: "sess-a", title: "Archive · stored" },
    { id: "sess-b", title: "Device copy · two" },
    { id: "sess-x" },
  ]);
  const ask = (path: string, method = "GET") =>
    a.read(new Request("https://fixture.invalid/api/" + path, { method }), call);
  const page = await ask("sessions/sess-a/bootstrap");
  expect(await page.json()).toMatchObject({
    messages: [{ session_id: "sess-a", type: "snapshot", reached_start: false }],
  });
  expect((await ask("history/sess-a?before_seq=2")).ok).toBe(false);
  for (const path of [
    "sessions/sess-b/bootstrap",
    "sessions/n-c/bootstrap",
    "sessions/sess-a/hibernate",
  ])
    expect((await ask(path)).ok).toBe(false);
  expect((await ask("sessions/sess-a/bootstrap", "POST")).ok).toBe(false);
  expect(seen).toEqual(["/v1/archive", "/v1/archive/sess-a", "/v1/archive/sess-a?before=2"]);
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
