import { matcher, fieldAt, readObject, textBody } from "./fixture/inspect.ts";
import { expect, test } from "bun:test";
import { Both, route } from "./both.ts";
import { Matrix } from "./line.ts";
import { Service } from "./service.ts";
import type { Json } from "./wire.ts";

const now = (revision: number, more: Json = {}): Json => ({
  revision,
  folders: [],
  places: [],
  sessions: [],
  rows: [],
  ...more,
});
const cut = (): Response => new Response("", { status: 502 });
const refusal = (): Response => Response.json({ reason: "this folder no longer exists" }, { status: 409 });

/** A stand-in: `state` answers a read, each change takes the next reply. */
async function line(state: () => Json, replies: (() => Response)[], offers: Json = { folders: true }) {
  const asked: Json[] = [];
  const sent: Json[] = [];
  const reads: string[] = [];
  const it = new Matrix(
    new Service((path, init) => {
      if (path !== "/v1/folders")
        return Promise.resolve(Response.json({ tag: "listing", sessions: [] }));
      if (init.method === undefined) {
        reads.push(path);
        return Promise.resolve(Response.json(state()));
      }
      asked.push(readObject(init.body));
      return Promise.resolve(replies.shift()?.() ?? cut());
    }),
  );
  await it.connect((message) => sent.push(message), offers);
  const start = sent.splice(0);
  return { it, asked, sent, start, reads };
}
const sync = (state: string, name: string, args: Json, id = "c-1"): Json => ({
  type: "sync",
  state,
  id,
  name,
  args,
});
const patch = (messages: readonly Json[], state: string): Json | undefined =>
  messages.findLast((m) => m["type"] === "sync_patch" && m["state"] === state);

test("a line starts with the stored arrangement, an older service has none", async () => {
  const stored = now(4, {
    folders: [{ id: "f1", name: "One" }, { id: "f2", name: "Two", parent: "f1", project: "demo" }],
    places: [{ session: "n-a", folder: "f2" }, { session: "n-b" }],
    sessions: ["n-b", "n-a"],
    rows: ["session:n-b"],
  });
  const { start } = await line(() => stored, []);
  expect(patch(start, "folders")).toEqual({
    type: "sync_patch",
    state: "folders",
    version: 5,
    value: {
      folders: [
        { id: "f1", name: "One", parent: null, position: 0, project: null },
        { id: "f2", name: "Two", parent: "f1", position: 1, project: "demo" },
      ],
      placement: { "n-a": "f2", "n-b": "" },
    },
    confirmed: [],
    resync: true,
  });
  expect(patch(start, "order")?.["value"]).toEqual(["n-b", "n-a"]);
  expect(patch(start, "workspace-order")?.["value"]).toEqual(["session:n-b"]);
  const older = await line(() => stored, [], {});
  expect(patch(older.start, "folders")?.["value"]).toEqual({ folders: [], placement: {} });
  expect(older.reads).toEqual([]);
  await older.it.receive(sync("folders", "rename", { id: "f1", name: "x" }));
  expect(older.asked).toEqual([]);
  expect(older.sent[0]).toMatchObject({ type: "command_result", session_id: "", cmid: "c-1" });
});

test("without an answer the page keeps what it knew", async () => {
  const { start } = await line(() => ({ nothing: 1 }), []);
  expect(patch(start, "folders")).toBeUndefined();
});

test("each change of the page reaches the service in its order", async () => {
  const changes: [Json, Json][] = [
    [
      sync("folders", "create", { id: "f1", name: "One", parent: null, project: null, defaults: {} }),
      { tag: "create", id: "f1", name: "One" },
    ],
    [sync("folders", "rename", { id: "f1", name: "Two" }), { tag: "rename", id: "f1", name: "Two" }],
    [sync("folders", "move", { id: "f1", parent: null }), { tag: "move", id: "f1" }],
    [
      sync("folders", "reorder", { parent: "f0", order: ["f2", "f1"] }),
      { tag: "sort", parent: "f0", order: ["f2", "f1"] },
    ],
    [sync("folders", "bind", { id: "f1", project: "demo" }), { tag: "bind", id: "f1", project: "demo" }],
    [
      sync("folders", "place", { session_ids: ["n-a"], folder: null }),
      { tag: "file", sessions: ["n-a"] },
    ],
    [sync("folders", "remove", { id: "f1", top: true }), { tag: "remove", id: "f1" }],
    [sync("order", "reorder", { order: ["n-a"] }), { tag: "sort_sessions", order: ["n-a"] }],
    [
      sync("workspace-order", "reorder", { order: ["session:n-a"] }),
      { tag: "sort_rows", order: ["session:n-a"] },
    ],
  ];
  const replies = changes.map((_, i) => () => Response.json(now(i + 1)));
  const { it, asked, sent } = await line(() => now(0), replies);
  await Promise.all(changes.map(([message]) => it.receive(message)));
  expect(asked).toEqual(changes.map(([, change]) => ({ operation: "c-1", change })));
  expect(patch(sent, "workspace-order")).toMatchObject({ version: 10, confirmed: ["c-1"] });
  expect(patch(sent, "folders")).toMatchObject({ version: 10, confirmed: [] });
  // Defaults of a folder are not kept, so none is made without them.
  await it.receive(sync("folders", "create", { id: "f9", name: "x", defaults: { project: "demo" } }));
  await it.receive(sync("folders", "defaults", { id: "f1", values: {} }));
  expect(asked).toHaveLength(changes.length);
});

test("a lost answer is asked for again once, then nothing is claimed", async () => {
  const rename = sync("folders", "rename", { id: "f1", name: "x" });
  const again = await line(() => now(1), [cut, () => Response.json(now(2))]);
  await again.it.receive(rename);
  expect(again.asked).toHaveLength(2);
  expect(again.asked[1]).toEqual(again.asked[0]);
  expect(patch(again.sent, "folders")?.["confirmed"]).toEqual(["c-1"]);
  let revision = 1;
  const lost = await line(() => now(revision), []);
  revision = 2;
  await lost.it.receive(rename);
  expect(lost.asked).toHaveLength(2);
  expect(lost.sent[0]).toMatchObject({ outcome: "rejected", message: matcher(expect.stringContaining("Not confirmed")) });
  expect(patch(lost.sent, "folders")).toMatchObject({ version: 3, confirmed: [] });
  const refused = await line(() => now(1), [refusal]);
  await refused.it.receive(rename);
  expect(refused.asked).toHaveLength(1);
  expect(refused.sent.map((m) => m["message"])).toEqual(
    Array<string>(2).fill("Not changed: this folder no longer exists"),
  );
});

test("the refusal reaches the page, although it names no session", () => {
  const seen: Json[] = [];
  const both = new Both({ read: () => [], write: () => {} }, (message) => seen.push(message));
  both.deviceOnly([]);
  both.receive("new", { type: "sessions", sessions: [] });
  both.receive("new", { type: "bootstrap_complete" });
  const refusal = { type: "command_result", session_id: "", cmid: "c-1", outcome: "rejected" };
  both.receive("new", refusal);
  expect(seen).toContainEqual(refusal);
});

test("only a page without the old server arranges here", () => {
  const message = sync("folders", "rename", { id: "f1", name: "x" });
  expect(route(message, new Set(["old", "new"]))).toEqual({ tag: "to", side: "old" });
  expect(route(message, new Set(["new"]), true)).toEqual({ tag: "to", side: "new" });
  expect(route(message, new Set(), true)).toMatchObject({ reason: matcher(expect.stringContaining("is kept")) });
  expect(route(sync("title", "rename", {}), new Set(["new"]), true).tag).toBe("refused");
});

test("folder preferences distinguish inherited and blocked values", async () => {
  const defaults = [{ field: "project" }, { field: "machine", value: "one" }];
  const state = now(1, { folders: [{ id: "f1", name: "First", defaults }] });
  const { it, asked, sent } = await line(() => now(0), [() => Response.json(state), () => Response.json(now(2))],
    { folders: true, folder_defaults: true });
  await it.receive(sync("folders", "create", { id: "f1", name: "First", defaults: { project: null, machine: "one" } }));
  expect(asked[0]?.["change"]).toMatchObject({ tag: "create", defaults });
  expect(patch(sent, "folders")?.["value"]).toMatchObject({ folders: [{ defaults: { project: null, machine: "one" } }] });
  await it.receive(sync("folders", "defaults", { id: "f1", values: { machine: null }, inherit: ["project"] }, "c-2"));
  expect(asked[1]?.["change"]).toEqual({ tag: "defaults", id: "f1", values: [{ field: "machine" }], inherit: ["project"] });
});

test("detach is a separate preference on the shared list", async () => {
  const before = await line(() => now(0), []);
  expect((await before.it.detach("n-one", { detached: true })).ok).toBe(false);
  expect(before.asked).toHaveLength(0);
  const { it, asked } = await line(() => now(0), [() => Response.json(now(1, { detached: ["n-one"] }))],
    { folders: true, sidebar_detach: true });
  expect((await it.detach("n-one", { detached: "true" })).status).toBe(400);
  expect((await it.detach("n-one", { detached: true })).ok).toBe(true);
  expect(asked[0]?.["change"]).toEqual({ tag: "sidebar_detach", session: "n-one", detached: true });
});

test("folder Trash requires its own offer, sends one revision and exposes the old timestamp", async () => {
  const live = now(4, { folders: [{ id: "f", name: "Work" }] });
  const gone = now(5, { folders: [{ id: "f", name: "Work", trashed_ms: 100, trash_batch: "batch" }] });
  const message = { type: "trash_items", folder_ids: ["f"], session_ids: [] };
  const off = await line(() => live, [], { folders: true, trash: true });
  await off.it.receive(message);
  expect(off.asked).toEqual([]);
  const { it, sent, asked } = await line(() => live, [() => Response.json(gone)], { folders: true, trash: true, folder_trash: true });
  await it.receive({ ...message, session_ids: ["n-a"] });
  expect(asked).toEqual([]);
  await it.receive(message);
  expect(asked[0]?.["change"]).toEqual({ tag: "folder_trash", id: "f", revision: 4, only: false });
  expect(sent.some((m) => JSON.stringify(m).includes('"trashed_at_ms":100'))).toBe(true);
  expect(asked).toHaveLength(1);
});

test("folder-only undo requires the original receipt and never replays a lost answer", async () => {
  const live = now(4, { folders: [{ id: "f", name: "Work" }], places: [{ session: "n-a", folder: "f" }] });
  const gone = now(5, { folders: [{ id: "f", name: "Work", trashed_ms: 100 }], places: [{ session: "n-a" }] });
  const { it, asked } = await line(() => live, [() => Response.json(gone), cut], { folders: true, trash: true, folder_trash: true });
  const result: unknown = await (await it.folderOnly("f", false)).json();
  expect(fieldAt(result, "moved_sessions")).toEqual([{ session_id: "n-a", was_implicit: false }]);
  expect((await it.folderOnly("f", true)).ok).toBe(false);
  expect((await it.folderOnly("f", true, textBody(fieldAt(result, "receipt_id")))).ok).toBe(false);
  expect(asked).toHaveLength(2);
  expect(asked[1]?.["change"]).toEqual({ tag: "folder_restore", id: "f", revision: 5, receipt: asked[0]?.["operation"] });
});
