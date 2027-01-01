import { matcher, readObject, objectValue, objects, required } from "./fixture/inspect.ts";
import { expect, test } from "bun:test";
import { question } from "./question.ts";
import { learnDrafts } from "./trash.ts";
import { Library } from "./library.ts";
import type { Json } from "./wire.ts";

import { row, state, gone, ON, world, trashed, said } from "./trashFixtures.ts";
const FOLDERS = { ...ON, folders: true, folder_trash: true };
/** Two folders in Trash: in the first a session, a folder with another session, and two drafts. */
function filed(replies: ((ask: Json) => Response)[] = [], more: Json[] = [], offers: Json = FOLDERS) {
  const at = { trashed_ms: 5, trash_batch: "one" };
  const shelf = {
    revision: 3,
    folders: [
      { ...at, id: "f", name: "Work" },
      { ...at, id: "g", parent: "f", name: "Inside" },
      { ...at, id: "h", name: "Other", trash_batch: "two" },
    ],
    places: [{ session: "n-a", folder: "f" }, { session: "n-b", folder: "g" }],
    sessions: [],
    rows: [],
  };
  const rows = [trashed("n-a", 7), trashed("n-b", 8), trashed("n-c", 9), ...more];
  const it = world(rows, replies, offers, [], () => structuredClone(shelf));
  const notes = (revision = 1, parent: string | null = "g") =>
    learnDrafts({
      entries: [
        { id: "live", revision, parent_id: parent },
        { id: "gone", revision: 4, deleted: true, trashed_at_ms: 2, parent_id: "f" },
        { id: "away", revision: 6, parent_id: "elsewhere" },
      ],
      purged: [],
    });
  notes();
  const live = { id: "live", expected_revision: 1, expected_trashed_at_ms: 5 };
  const body = (): Json => ({
    folders: [{ id: "f", expected_trashed_at_ms: 5, expected_subfolders: ["g"], expected_sessions: ["n-a", "n-b"] }],
    sessions: it.plan("n-a", "n-b")["sessions"],
    drafts: [live, { id: "gone", expected_revision: 4, expected_trashed_at_ms: 2 }],
  });
  return { ...it, shelf, rows, notes, live, body };
}

test("one folder goes with exactly what its question showed", async () => {
  const it = filed([() => state({ done: true, gone: gone("n-a", "n-b"), drafts: [{ id: "live", revision: 2 }, { id: "gone", revision: 5 }] })]);
  await it.connect();
  it.opens("item");
  // What is beside the folder has no part in it.
  await it.line.changed("n-c");
  const reply = await it.yes(it.body());
  expect(await said(reply)).toMatchObject([200, { purged_drafts: [{ id: "live", purged: true }, { id: "gone", purged: true }] }]);
  expect(it.asked).toEqual([
    {
      tag: "erase",
      operation: matcher(expect.stringMatching(/^t-/)),
      folders: { revision: 3, items: ["f", "g"].map((id) => ({ id, batch: "one", trashed_ms: 5 })) },
      sessions: [{ session: "n-a", version: 7, content: 107 }, { session: "n-b", version: 8, content: 108 }],
      drafts: [{ id: "live", revision: 1, trashed_ms: 5 }, { id: "gone", revision: 4, trashed_ms: 2 }],
    },
  ]);
  expect(it.removed()).toEqual(["n-a", "n-b"]);
});

test("a folder stays when anything of it changed behind the open question", async () => {
  type World = ReturnType<typeof filed>;
  const news: Record<string, (it: World) => unknown> = {
    "new content": (it) => (it.rows.splice(1, 1, trashed("n-b", 8, { trash_content: 109 })), it.line.changed("n-b")),
    "a session came back": (it) => (it.rows.splice(1, 1, row("n-b")), it.line.changed("n-b")),
    "an edited draft": (it) => it.notes(2),
    "a draft moved out": (it) => it.notes(1, null),
    "a draft moved within": (it) => it.notes(1, "f"),
    "a draft moved in": () => learnDrafts({ id: "late", revision: 1, parent_id: "f" }),
    "a session moved in": (it) => (it.shelf.revision++, it.shelf.places.push({ session: "n-c", folder: "f" }), it.connect()),
    "a new move": (it) => (it.shelf.revision++, (required(it.shelf.folders[1]).trash_batch = "three"), it.connect()),
  };
  for (const [what, happens] of Object.entries(news))
    for (const latest of [false, true]) {
      const it = filed();
      await it.connect();
      it.opens("item");
      const before = it.body();
      await happens(it);
      const reply = await it.yes(latest ? { ...it.body(), drafts: [{ ...it.live, expected_revision: 2 }, (objects(it.body()["drafts"]))[1]] } : before);
      expect([what, reply.status]).toEqual([what, 409]);
      expect(it.asked).toEqual([]);
    }
});

test("one yes is for one folder and nothing beside it", async () => {
  const it = filed();
  await it.connect();
  const body = it.body();
  const other = { id: "h", expected_trashed_at_ms: 5, expected_subfolders: [], expected_sessions: [] };
  const drafts = objects(body["drafts"]);
  for (const wrong of [
    { folders: [...(objects(body["folders"])), other] },
    { sessions: it.plan("n-a", "n-b", "n-c")["sessions"] },
    { sessions: it.plan("n-a")["sessions"] },
    { drafts: drafts.slice(1) },
    { drafts: [] },
    { drafts: [drafts[0], drafts[0]] },
    { drafts: [...drafts, { id: "away", expected_revision: 6, expected_trashed_at_ms: 5 }] },
  ]) {
    it.opens("item");
    expect((await it.yes({ ...body, ...wrong })).status).toBe(409);
  }
  expect(it.asked).toEqual([]);
});

test("a folder names the session whose sub-sessions are not in it", async () => {
  const it = filed([], [trashed("n-child", 10, { trash_root: 7, parent: "n-a" })]);
  await it.connect();
  it.opens("item");
  const [status, reply] = await said(await it.yes(it.body()));
  const body=objectValue(reply);
  expect([status, body["error"]]).toEqual([409, expect.stringContaining('"Work n-a" has sub-sessions outside this folder')]);
  expect(it.asked).toEqual([]);
});

test("Empty Trash takes a draft that is there only with its folder", async () => {
  const it = filed([() => state({ done: true })]);
  await it.connect();
  const other = { id: "h", expected_trashed_at_ms: 5, expected_subfolders: [], expected_sessions: [] };
  const all = (): Json => ({ ...it.body(), folders: [...(objects(it.body()["folders"])), other], sessions: it.plan("n-a", "n-b", "n-c")["sessions"] });
  it.opens("all");
  it.notes(2);
  expect((await it.yes(all())).status).toBe(409);
  it.notes();
  it.opens("all");
  expect((await it.yes({ ...all(), drafts: (objects(all()["drafts"])).slice(1) })).status).toBe(409);
  expect(it.asked).toEqual([]);
  it.opens("all");
  expect((await it.yes(all())).status).toBe(200);
  expect(it.asked).toHaveLength(1);
});

test("a draft alone goes only as its question showed it", async () => {
  const it = filed();
  await it.connect();
  const sent: unknown[] = [];
  const library = new Library((path, init) => {
    sent.push([path, readObject(init.body)]);
    return Promise.resolve(Response.json({ purged: ["live"] }));
  });
  await library.bind("person", "set");
  const purge = (targets: Json[], confirmed = true) => {
    if (confirmed) question.confirms();
    return library.request(
      new Request("https://fixture.invalid/api/drafts/purge", { method: "POST", headers: { "x-cowboy-dataset": "set" }, body: JSON.stringify({ targets }) }),
      FOLDERS,
    );
  };
  it.opens("item");
  expect((await purge([it.live], false)).status).toBe(409);
  // The page names what its list holds by now.
  it.notes(2);
  expect((await purge([{ ...it.live, expected_revision: 2 }])).status).toBe(409);
  it.notes();
  it.opens("item");
  expect((await purge([it.live, it.live])).status).toBe(409);
  it.opens("item");
  required(it.shelf.folders[1]).trashed_ms = 6;
  await it.connect();
  expect((await purge([{ ...it.live, expected_trashed_at_ms: 6 }])).status).toBe(409);
  expect(sent).toEqual([]);
  const now = { ...it.live, expected_trashed_at_ms: 6 };
  it.opens("item");
  expect((await purge([now])).status).toBe(200);
  expect(sent).toEqual([["/v1/drafts/library/purge", { targets: [now] }]]);
  expect((await purge([now], false)).status).toBe(409);
});

test("a folder can go after a session in it went alone", async () => {
  const it = filed([() => state({ done: true, gone: gone("n-b") }), () => state({ done: true, gone: gone("n-a") })]);
  await it.connect();
  expect((await it.purge(it.plan("n-b"))).status).toBe(200);
  it.opens("item");
  const body = it.body();
  const [folder] = objects(body["folders"]);
  const reply = await it.yes({ ...body, folders: [{ ...folder, expected_sessions: ["n-a"] }], sessions: it.plan("n-a")["sessions"] });
  expect(reply.status).toBe(200);
  expect(it.asked).toHaveLength(2);
});

test("ordinary Trash without deletion never polls the retention endpoint", async () => {
  const { line, connect, asked } = world([], [], { trash: true });
  await connect();
  for (let i = 0; i < 2; i++) expect(await line.trashWaits("d")).toBeUndefined();
  expect(asked).toEqual([]);
});

test("a closed purge says so before checking the draft revision", async () => {
  const library = new Library(() => { throw new Error("no purge"); });
  await library.bind("person","set");
  const answer = await library.request(new Request("https://fixture.invalid/api/drafts/purge", {
    method:"POST",headers:{"x-cowboy-dataset":"set"},body:JSON.stringify({targets:[]}),
  }), {draft_library:true});
  expect(answer.status).toBe(409);
  expect(await answer.text()).toContain("switched off");
});

test("confirmed erasure drops only the named folder if the follow-up read is lost", async () => {
  learnDrafts({entries:[], purged:[]});
  let cutRead = false;
  const f = { id:"f", name:"Work", trashed_ms:5, trash_batch:"one" };
  const shelf = () => {
    if (cutRead) throw new Error("offline");
    return { revision:3, folders:[f,{id:"safe",name:"Keep"}], places:[], sessions:[], rows:[] };
  };
  const it = world([], [() => {cutRead = true; return state({done:true});}], FOLDERS, [], shelf);
  await it.connect();
  it.opens("item");
  expect((await it.yes({...it.plan(), folders:[{id:"f",expected_trashed_at_ms:5,expected_sessions:[],expected_subfolders:[]}]})).status).toBe(200);
  expect(it.told.filter(p=>p["state"]==="folders").at(-1)?.["value"]).toMatchObject({folders:[{id:"safe"}]});
});

test("a delayed directory and a prefetched opening cannot revive a confirmed deletion", async () => {
  const { line, connect, told, purge, plan } = world(
    [trashed("n-a", 7), row("n-b")],
    [() => state({ done: true, gone: gone("n-a") })],
  );
  await connect();
  line.earlyConversation("n-a");
  expect((await purge(plan("n-a"))).ok).toBe(true);
  told.length = 0;
  // Both answers have the contents they had before the deletion.
  await line.refresh(new AbortController().signal);
  const list = told.find(message => message["type"] === "sessions");
  expect(list?.["sessions"]).toEqual([expect.objectContaining({ id: "n-b" })]);
  expect(await line.bootstrap("n-a")).toBeUndefined();
  line.close();
});
