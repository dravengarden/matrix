import { readObject } from "./fixture/inspect.ts";
import { test, expect } from "bun:test";
import { Library } from "./library.ts";
import { offered } from "./manage.ts";
import type { Json } from "./wire.ts";

test("the document library is separate from session drafts and scoped to this signed-in dataset", async () => {
  const requests: string[] = [];
  const library = new Library(async (path, init) => {
    requests.push(path);
    expect(new Headers(init.headers).get("matrix-library")).toMatch(/^[a-f0-9]{64}$/);
    return Response.json({ entries: [{ id: "one" }], purged: [{ id: "two", purged: true }] });
  });
  const req = (path: string, key = "local") => new Request("https://example.invalid/api/drafts" + path, {
    headers: { "x-cowboy-dataset": key },
  });
  const on = offered({ draft_library: true });
  await library.bind("reader", "local");
  expect((await library.request(req(""), offered({ drafts: true }))).status).toBe(503);
  expect((await library.request(req("", "other"), on)).status).toBe(428);
  expect((await library.request(req("/a/restore-to-session"), on)).status).toBe(404);
  expect(requests).toEqual([]);
  await library.request(req("/one/history/index"), on);
  const patches: Json[] = [];
  await library.announce((m) => patches.push(m), new AbortController().signal);
  expect(requests).toEqual(["/v1/drafts/library/one/history/index", "/v1/drafts/library"]);
  expect(patches[0]).toMatchObject({ state: "drafts", value: [{ id: "one" }, { id: "two", purged: true }] });
});

test("session Trash and Undo use the bound library and preserve the page's conditions", async () => {
  const calls: unknown[] = [];
  const library = new Library(async (path, init) => {
    expect(path).toBe("/v1/drafts/library/session/change");
    expect(new Headers(init.headers).get("matrix-library")).toMatch(/^[a-f0-9]{64}$/);
    if (typeof init.body === "string") calls.push(readObject(init.body));
    return Response.json({});
  });
  await library.bind("reader","mine");
  const req = (path: string, body: Json, dataset = "mine") => new Request("https://local/api/" + path, {
    method:"POST", headers:{"x-cowboy-dataset":dataset}, body:JSON.stringify(body),
  });
  const on = {draft_library:true, drafts:true};
  const path = "sessions/n-a/drafts/d/trash";
  const trash = { operation_id:"op",expected_text:"draft",expected_content:[],expected_schedule:null,title:"draft",attachments:[] };
  expect((await library.request(req(path,trash,"other"),on)).status).toBe(428);
  expect((await library.request(req(path,trash),on)).status).toBe(200);
  const undo = {operation_id:"u",session_id:"n-a",expected_revision:1,expected_trashed_at_ms:17};
  expect((await library.request(req("drafts/sd-x/restore-to-session",undo),on)).status).toBe(200);
  expect(calls).toEqual([{...trash,action:"trash",session:"n-a",id:"d"},{...undo,action:"restore",id:"sd-x"}]);
});

test("a refused scheduled draft removal warns that the timer may still fire", async () => {
  const library = new Library(async () => Response.json({ error: "Draft conflict" }, { status: 409 }));
  await library.bind("reader", "mine");
  const remove = (expected_schedule: unknown) => library.request(
    new Request("https://local/api/sessions/n-a/drafts/d/trash", {
      method: "POST", headers: { "x-cowboy-dataset": "mine" },
      body: JSON.stringify({ expected_schedule }),
    }),
    { draft_library: true, drafts: true },
  );
  const result = await remove({ fire_at_ms: 10, delivery: "back" });
  expect(result.status).toBe(409);
  expect(await result.json()).toEqual({ error: "Could not move this draft to Trash. It may still send at its scheduled time." });
  expect(await (await remove(null)).json()).toEqual({ error: "Draft conflict" });
});
