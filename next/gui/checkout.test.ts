import { fieldAt, readObject, objects } from "./fixture/inspect.ts";
import { isTruthy } from "./truth.ts";
import { expect } from "bun:test";
import { sleep, test } from "./fixture/time.ts";
import { Checkout, checkoutRead } from "./checkout.ts";
import { inspect } from "./paths.ts";
import { Service } from "./service.ts";
import type { Json } from "./wire.ts";

const SESSION = "n-one";
type Answer = (path: string, asked: Json) => Response | Promise<Response>;
function reader(answer: Answer, offered = true) {
  const checkout = new Checkout(
    new Service(async (path, init) => answer(path, readObject(init.body))),
    () => ({ tree: offered, changes: offered }),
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
  const code: unknown = await (await read("tree", { path: "src" })).json();
  expect(objects(fieldAt(code, "entries")).map((entry: Json) => [entry["path"], entry["kind"]])).toEqual([
    ["src/bin", "directory"],
    ["src/a.rs", "file"],
  ]);
  const artifacts: unknown = await (await read("artifacts/tree", { root: "src" })).json();
  expect(fieldAt(artifacts, "truncated")).toBe(true);
  expect(objects(fieldAt(artifacts, "entries")).map((entry: Json) => entry["kind"])).toEqual(["dir", "file"]);
});

test("text comes in pieces of one revision", async () => {
  const asked: Json[] = [];
  const read = reader((_, ask) => {
    asked.push(ask);
    return ask["offset"] === undefined ? part({ text: "ab", next: 2 }) : part({ text: "cd" });
  });
  const first: unknown = await (await read("file", { path: "a.txt" })).json();
  expect(first).toMatchObject({ text: "ab", truncated: true, nextCursor: "2:a-1" });
  const second: unknown = await (await read("file", { path: "a.txt", cursor: "2:a-1" })).json();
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
  for (const what of ["tree", "file", "file-raw", "search", "artifacts/tree", "artifacts/file", "changes", "diff"])
    expect((await read(what, { path: "a", root: "" })).status).toBe(409);
  for (const what of ["manifest", "checks", "repository", "specs"])
    expect((await read(what)).status).toBe(200);
});

test("two questions at a time, and a page that left asks no more", async () => {
  const open: ((reply: Response) => void)[] = [];
  const read = reader(() => new Promise((resolve) => open.push(resolve)));
  const left = new AbortController();
  const all = [read("tree"), read("tree"), read("tree", {}, left.signal)];
  await sleep(1);
  expect(open).toHaveLength(2);
  left.abort();
  open[0]?.(Response.json({ entries: [], truncated: false }));
  expect((await all[0])?.status).toBe(200);
  await expect(all[2]).rejects.toThrow();
  await sleep(1);
  expect(open).toHaveLength(2);
  open[1]?.(Response.json({ entries: [], truncated: false }));
  await all[1];
});

test("changes since the last commit or the start, and the diff of one", async () => {
  const start = "refs/matrix/session-bases/" + SESSION;
  const asked: [string, Json][] = [];
  const read = reader((path, ask) => {
    asked.push([path, ask]);
    if (path === "/v1/diff")
      return Response.json({ text: "--- a/old\n+++ b/new.rs\n@@ -1 +1,2 @@\n-a\n+b\n+c\n", limited: false, mark: "m1" });
    const entry = { path: "new.rs", old: "old.rs", status: "renamed", added: 2, removed: 1, mark: "m1" };
    return Response.json({ entries: [entry], truncated: false, hidden: 1, base: true, revision: "v1" });
  });
  const [list, manifest] = await Promise.all([read("changes"), read("manifest")]);
  expect(await list?.json()).toMatchObject({
    changes: [{ path: "new.rs", oldPath: "old.rs", fingerprint: "m1", additions: 2, staged: false, unstaged: true }],
    comparisons: [{ reference: start }],
    defaultComparison: start,
    hiddenCount: 1,
  });
  expect(await manifest?.json()).toMatchObject({ changeCount: 1, revision: "v1" });
  // One answer served both.
  expect(asked).toEqual([["/v1/changes", { session: SESSION, base: false }]]);
  expect(await (await read("changes", { comparison: start })).json()).toMatchObject({ comparison: start, changes: [{unstaged:false}] });
  expect(asked[1]?.[1]).toEqual({ session: SESSION, base: true });
  const query = { path: "new.rs", comparison: start, context: "5", showWhitespace: "false" };
  expect(await (await read("diff", query)).json()).toMatchObject({
    added: 2,
    removed: 1,
    changeFingerprint: "m1",
    truncated: false,
  });
  expect(asked[2]?.[1]).toEqual({
    session: SESSION, path: "new.rs", old: "old.rs", base: true, context: 5, whitespace: false,
  });
  for (const comparison of ["refs/heads/main", "refs/matrix/session-bases/n-two", "committed:" + start]) {
    expect((await read("changes", { comparison })).status).toBe(404);
    expect((await read("diff", { path: "new.rs", comparison })).status).toBe(404);
  }
  expect(asked).toHaveLength(3);
});

test("repository questions stay on their session and answer the old protocol", async () => {
  const oid = "a".repeat(40);
  const commit = { oid, parents: [], author: "A", date: "2025-01-01T00:00:00Z" };
  const requests: string[] = [];
  const checkout = new Checkout(
    new Service(async (path, init) => {
      requests.push(path);
      const asked: Json = readObject(init.body);
      expect(asked["session"]).toBe(SESSION);
      if (path.endsWith("/log")) return Response.json({
        head: oid, branch: "main", commits: [{ ...commit, subject: "Initial" }], truncated: false,
      });
      expect(asked["oid"]).toBe(oid);
      if (path.endsWith("/commit")) return Response.json({
        ...commit, message: "Initial", email: "", files: [{ path: "a", status: "added" }], truncated: false,
      });
      expect(asked["path"]).toBe("a");
      return Response.json({ text: "--- /dev/null\n+++ b/a\n@@ -1 +1,2 @@\n--- before\n+++ after\n+hi", limited: false, mark: oid });
    }),
    (id) => ({ tree: false, changes: false, repository: id === SESSION }),
    async () => ({ files: [] }),
  );
  const read = (what: string, session = SESSION) => checkout.answer({
    session, what, signal: new AbortController().signal, query: new URLSearchParams({ oid, path: "a" }),
  });
  expect((await read("commit", "n-other")).status).toBe(409);
  expect(await (await read("repository")).json()).toMatchObject({
    commits: [{ oid, authoredAt: commit.date, decorations: ["HEAD -> main"] }], historyTruncated: false,
  });
  expect(await (await read("commit")).json()).toMatchObject({ oid, authorEmail: "", filesTruncated: false });
  expect(await (await read("commit-diff")).json()).toMatchObject({ revision: oid, added: 2, removed: 1 });
  expect(requests).toEqual(["/v1/repository/log", "/v1/repository/commit", "/v1/repository/patch"]);
});

test("extension and repository requests share the Machine checkout limit", async () => {
  const release = Promise.withResolvers<void>();
  let started = 0;
  const reader = new Checkout(new Service(async (path) => {
    started++;
    await release.promise;
    return Response.json(path === "/v1/extensions" ? {type:"inventory",extensions:[],remotes:[]} :
      {head:"a".repeat(40),commits:[],truncated:false});
  }), () => ({tree:true, changes:true, extensions:true, repository:true}), async () => ({files:[]}));
  const pending = ["extensions", "extensions", "repository"].map((what) => reader.answer({
    session:SESSION, what, signal:new AbortController().signal, query:new URLSearchParams(),
  }));
  expect(started).toBe(2);
  release.resolve();
  const pages = await Promise.all(pending);
  expect(pages.map((page) => page.status)).toEqual([200,200,200]);
  expect(started).toBe(3);
});

test("content search uses visible text only, smart case, UTF-16 and reports a partial file", async () => {
  const read = reader((path,ask) => {
    if (path === "/v1/tree") return Response.json({entries:[
      {name:"icon",directory:false},{name:"lib",directory:true},
    ].filter(entry => !isTruthy(ask["path"]) || !entry.directory).map(entry => isTruthy(ask["path"]) ? {...entry,name:"a.txt"} : entry),truncated:false});
    if (ask["path"] === "icon") return part({binary:true});
    expect(ask["path"]).toBe("lib/a.txt");
    return part({text:"X\n😀Foo.bar\nFooXbar",next:50});
  });
  const search = async (q:string) : Promise<unknown> => (await read("content-search",{q})).json();
  expect(await search("foo.bar")).toMatchObject({matches:[{path:"lib/a.txt",line:2,column:3}],filesScanned:1,filesSkipped:1,stopped:"bytes"});
  expect(await search("FOO")).toMatchObject({matches:[]});
  expect((await read("content-search",{q:""})).status).toBe(422);
  expect(checkoutRead("/api/code/sessions/n-one/content-search")?.what).toBe("content-search");
});

test("a failed Changes read cannot advertise a clean checkout", async () => {
  let reads = 0;
  const read = reader(() => {
    reads++;
    return Response.json({ reason: "Checkout reader unavailable" }, { status: 503 });
  });
  const replies = await Promise.all([read("manifest"), read("changes")]);
  for (const reply of replies) {
    expect(reply.status).toBe(503);
    expect(await reply.json()).toEqual({ error: "Checkout reader unavailable", code: null });
  }
  expect(reads).toBe(1);
});
