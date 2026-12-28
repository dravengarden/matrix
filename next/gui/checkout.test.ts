import { expect, test } from "bun:test";
import { Checkout, checkoutRead } from "./checkout.ts";
import { inspect } from "./paths.ts";
import { Service } from "./service.ts";
import type { Json } from "./wire.ts";

const SESSION = "n-one";
type Answer = (path: string, asked: Json) => Response | Promise<Response>;
function reader(answer: Answer, tree = true) {
  const checkout = new Checkout(
    new Service(async (path, init) => answer(path, JSON.parse(String(init.body)))),
    () => ({ tree }),
    (_, query) => Promise.resolve({ files: [query + ".rs"] }),
  );
  return async (what: string, query: Record<string, string> = {}, signal?: AbortSignal) =>
    checkout.answer({
      session: SESSION,
      what,
      query: new URLSearchParams(query),
      signal: signal ?? new AbortController().signal,
    });
}
const part = (fields: object) => Response.json({ size: 4, revision: "a-1", text: "", ...fields });

test("only reads of the checkout of a new session have an address", async () => {
  expect(checkoutRead("/api/code/sessions/n-one/tree")).toEqual({ session: SESSION, what: "tree" });
  expect(checkoutRead("/api/sessions/n-one/artifacts/file")?.what).toBe("artifacts/file");
  for (const path of ["code/sessions/old/tree", "code/sessions/n-one/lsp", "code/sessions/n-one/tree/x"])
    expect(checkoutRead("/api/" + path)).toBeUndefined();
  const ask = (path: string, method: string) =>
    inspect(new Request("https://matrix.invalid/api/" + path, { method }));
  expect(await ask("code/sessions/n-one/file?path=a", "GET")).toBe("new");
  for (const method of ["POST", "PUT", "DELETE"])
    expect(await ask("code/sessions/n-one/file?path=a", method)).toBe("refused");
  expect(await ask("sessions/n-one/specs", "PUT")).toBe("refused");
  expect(await ask("code/sessions/old/file?path=a", "GET")).toBe("old");
});

test("directories in both shapes", async () => {
  const read = reader((path, asked) => {
    expect(path).toBe("/v1/tree");
    expect(asked).toEqual({ session: SESSION, path: "src" });
    return Response.json({
      entries: [
        { name: "bin", directory: true },
        { name: "a.rs", directory: false },
      ],
      truncated: true,
    });
  });
  const code = await (await read("tree", { path: "src" })).json();
  expect(code.entries.map((entry: Json) => [entry["path"], entry["kind"]])).toEqual([
    ["src/bin", "directory"],
    ["src/a.rs", "file"],
  ]);
  const artifacts = await (await read("artifacts/tree", { root: "src" })).json();
  expect(artifacts.truncated).toBe(true);
  expect(artifacts.entries.map((entry: Json) => entry["kind"])).toEqual(["dir", "file"]);
});

test("text comes in pieces of one revision", async () => {
  const asked: Json[] = [];
  const read = reader((_, ask) => {
    asked.push(ask);
    return ask["offset"] === undefined ? part({ text: "ab", next: 2 }) : part({ text: "cd" });
  });
  const first = await (await read("file", { path: "a.txt" })).json();
  expect(first).toMatchObject({ text: "ab", truncated: true, nextCursor: "2:a-1" });
  const second = await (await read("file", { path: "a.txt", cursor: "2:a-1" })).json();
  expect(second).toMatchObject({ text: "cd", truncated: false });
  expect(asked[1]).toEqual({ session: SESSION, path: "a.txt", offset: 2, revision: "a-1" });
  expect(await (await read("artifacts/file", { path: "a.txt" })).json()).toMatchObject({
    encoding: "utf8",
    text: "abcd",
  });
});

test("a picture is bytes, markup is never a document", async () => {
  let count = 0;
  const read = reader((_, { path, offset }) => {
    count++;
    if (path !== "a.png") return part({ text: "<svg/>" });
    return offset === undefined
      ? part({ text: btoa("ab"), media: "image/png", next: 2 })
      : part({ text: btoa("cd"), media: "image/png" });
  });
  const raw = await read("file-raw", { path: "a.png" });
  expect(raw.headers.get("content-type")).toBe("image/png");
  expect(await raw.text()).toBe("abcd");
  expect(await (await read("artifacts/file", { path: "a.png" })).json()).toMatchObject({
    encoding: "base64",
    base64: btoa("abcd"),
  });
  // The second look asked for the first piece only.
  expect(count).toBe(3);
  expect((await read("file", { path: "a.png" })).status).toBe(415);
  expect((await read("file-raw", { path: "page.html" })).status).toBe(415);
  expect((await read("file-raw", { path: "a.svg" })).headers.get("content-type")).toBe("image/svg+xml");
});

test("a refusal keeps its reason, a busy service is asked again", async () => {
  let busy = 1;
  const read = reader(() =>
    busy-- > 0
      ? Response.json({ reason: "Too many" }, { status: 429 })
      : Response.json({ reason: "The Machine is away" }, { status: 503 }),
  );
  const refused = await read("file", { path: "a.txt" });
  expect(refused.status).toBe(503);
  expect(await refused.json()).toEqual({ error: "The Machine is away", code: null });
  for (const path of ["", "../a", "/etc/passwd", "a\0b"]) expect((await read("file", { path })).ok).toBe(false);
});

test("an older service is never asked", async () => {
  const read = reader(() => {
    throw new Error("asked");
  }, false);
  for (const what of ["tree", "file", "file-raw", "search", "artifacts/tree", "artifacts/file"])
    expect((await read(what, { path: "a", root: "" })).status).toBe(409);
  for (const what of ["manifest", "changes", "checks", "repository", "specs"])
    expect((await read(what)).status).toBe(200);
});

test("two questions at a time, and a page that left asks no more", async () => {
  const open: ((reply: Response) => void)[] = [];
  const read = reader(() => new Promise((resolve) => open.push(resolve)));
  const left = new AbortController();
  const all = [read("tree"), read("tree"), read("tree", {}, left.signal)];
  await Bun.sleep(1);
  expect(open).toHaveLength(2);
  left.abort();
  open[0]?.(Response.json({ entries: [], truncated: false }));
  expect((await all[0])?.status).toBe(200);
  expect(all[2]).rejects.toThrow();
  await Bun.sleep(1);
  expect(open).toHaveLength(2);
  open[1]?.(Response.json({ entries: [], truncated: false }));
  await all[1];
});
