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
