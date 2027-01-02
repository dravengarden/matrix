import { expect } from "bun:test";
import { test } from "./fixture/time.ts";
import { Matrix } from "./line.ts";
import { loadLists, saveLists } from "./listCopies.ts";
import { readOffers } from "./offers.ts";
import { type Listings, Service } from "./service.ts";

const row = (session: string) => ({
  session, title: session, created_ms: 1, changed_ms: 2, activity: "idle", approvals: 0, questions: 0,
  queued: 0, last: 0, provider: "codex", start: { tag: "ready" }, options: [{ id: "model", name: "Model" }],
});
const version = "a".repeat(64);
class Shelf {
  readonly rows = new Map<string, string>();
  readonly load = (key: string): string | null => this.rows.get(key) ?? null;
  readonly save = (key: string, text: string): void => { this.rows.set(key, text); };
}

test("a list begun behind the greeting of the watch is read once, any other one again", async () => {
  for (const [greeting, list, folders, again] of [
    [5, 6, 7, false], // all behind it
    [5, 4, 7, true], // a change before the watch may be missing in the list
    [5, 6, 4, true], // or in the folders
    [undefined, undefined, undefined, true], // a service that does not count
  ] as const) {
    const began = (at: number | undefined): Record<string, string> => at === undefined ? {} : { "matrix-began": String(at) };
    const call = async (path: string): Promise<Response> => {
      if (path === "/v1/watch") return new Response(JSON.stringify({ order: greeting, beat: true }) + "\n");
      if (path === "/v1/folders")
        return Response.json({ revision: 1, folders: [], places: [], sessions: [], rows: [] }, { headers: began(folders) });
      return Response.json({ tag: "listing", sessions: [row("n-a")] }, { headers: { "matrix-version": version, ...began(list) } });
    };
    const matrix = new Matrix(new Service(call));
    const watch = matrix.watch(new AbortController().signal);
    matrix.early(call);
    const watched = watch.next().then(() => undefined);
    await matrix.connect(() => undefined, { folders: true }, [], undefined, watched);
    expect(matrix.behind).toBe(again);
    matrix.close();
  }
});

test("a page that starts asks whether its last list and offers still hold", async () => {
  const shelf = new Shelf();
  const asked: (string | null)[] = [];
  const lists: Listings = new Map();
  const service = (from: Listings) => new Service(async (_, init) => {
    const known = new Headers(init.headers).get("matrix-known");
    asked.push(known);
    return known === version
      ? new Response(null, { status: 204, headers: { "matrix-version": version, "matrix-orders": "7/9,8/2" } })
      : Response.json({ tag: "listing", sessions: [row("n-a"), row("n-b")] }, { headers: { "matrix-version": version } });
  }, undefined, undefined, from);
  const full = await service(lists).command({ tag: "list" });
  saveLists(() => shelf, lists);
  const later: Listings = new Map();
  loadLists(() => shelf, later);
  const held = await service(later).command({ tag: "list" });
  expect(asked).toEqual([null, version]);
  expect(full).toMatchObject({ tag: "ok", response: { sessions: [{ changed_ms: 2 }, { changed_ms: 2 }] } });
  expect(held).toMatchObject({ tag: "ok", response: { sessions: [
    { ...row("n-a"), order: 7, changed_ms: 9 }, { ...row("n-b"), order: 8 }] } });
  // A copy that cannot be read costs the list in full, never the list.
  const broken: Listings = new Map();
  shelf.save("list-copies", shelf.load("list-copies")?.replace('"idle"', '"asleep"') ?? "");
  loadLists(() => shelf, broken);
  expect(broken.size).toBe(0);
});

test("offers are only reused on the word of the service", async () => {
  const shelf = new Shelf();
  const read = (answer: (known: string | null) => Response) => readOffers(
    async (_, init) => answer(new Headers(init.headers).get("matrix-known")), () => shelf, {});
  const first = await read(() => Response.json({ rename: true }, { headers: { "matrix-version": version } }));
  expect(await first.json()).toEqual({ rename: true });
  await new Promise(resolve => setTimeout(resolve, 5));
  const same = await read(known => new Response(null, { status: 204, headers: { "matrix-version": known ?? "", "matrix-ledger": "one" } }));
  expect([same.status, same.headers.get("matrix-ledger"), await same.json()]).toEqual([200, "one", { rename: true }]);
  // An older service, and one that was asked by somebody else, say the list itself.
  expect(await (await read(() => Response.json({ rename: false }))).json()).toEqual({ rename: false });
  expect((await read(() => new Response(null, { status: 401 }))).status).toBe(401);
});
