import { fieldAt, readObject, textBody, objectValue, objects } from "./fixture/inspect.ts";
import { expect } from "bun:test";
import { sleep, test } from "./fixture/time.ts";
import { Delivery } from "./dispatch.ts";
import { locks, Memory } from "./fixture/journal.ts";
import { commands, mayRepeat } from "./resend.ts";
import { retry } from "./retry.ts";
import { Service, type Call } from "./service.ts";

const mark = "a".repeat(24);
const session = "n-claude";
const operation = "one";
const path = "/v1/commands";
const input = "unsent:command:one";
const post = (body: unknown) => ({ method: "POST", body: JSON.stringify(body) });
const accepted = (body: string) =>
  Response.json(
    { tag: "accepted", session, operation: readObject(body)["operation"] },
    { headers: { "matrix-ledger": mark } },
  );

const cases = [
  { tag: "reevaluate", input_id: input },
  { tag: "create", provider: "claude-code" },
  { tag: "resume" },
  { tag: "pause", paused: false, pause_mark: "a".repeat(64) },
  { tag: "fork", source: "n-source", target: { account: "other", provider: "claude-code" } },
  { action: "send", revision: 2, text: "hello" },
];

for (const fields of cases)
  test(`cut, second tab and reload cannot press ${fields.tag ?? "handoff"} again`, async () => {
    const journal = new Memory(),
      lock = locks(),
      notices: string[] = [],
      posts: string[] = [];
    let active = true;
    const tab = (call: Call) =>
      new Delivery(
        "me",
        mark,
        journal,
        call,
        () => active,
        (t) => notices.push(t),
        lock,
        () => sleep(1),
      );
    const first = tab(async (_, init) => {
      posts.push(textBody(init.body));
      active = false;
      throw Error("cut before reaching service");
    });
    const second = tab(async (_, init) => {
      posts.push(textBody(init.body));
      return accepted(textBody(init.body));
    });
    const url = (fields.action != null && fields.action !== "") ? "/v1/handoff" : path;
    if (fields.tag === "reevaluate") {
      const service = new Service((p, i) => first.call(p, i));
      expect(await retry(service, { session, input, title: "test", reason: "held" })).toContain(
        "Retry unconfirmed",
      );
    } else {
      expect((await first.call(url, post({ ...fields, session, operation }))).ok).toBe(false);
    }
    active = true;
    await Promise.all([
      second.resume(),
      tab(async () => {
        posts.push("reload");
        return accepted("{}");
      }).resume(),
    ]);
    await sleep(15);
    expect(posts).toHaveLength(1);
    expect(journal.rows).toEqual([]);
    expect(notices.join(" ")).toContain("not confirmed");
  });

test("every service command has an explicit repeat rule", async () => {
  const types = objectValue(fieldAt(await Bun.file(
    new URL("../crates/service/descriptor.json", import.meta.url),
  ).json(),"types"));
  const variants = fieldAt(types, "Request", "variants");
  if(!Array.isArray(variants)) throw Error("Expected variants");
  const tags = variants.map((name: unknown) => {
    const field: unknown = objects(fieldAt(types,textBody(name),"fields")).find(f=>f["name"]==="tag");
    return textBody(fieldAt(types,textBody(fieldAt(field, "type")),"value"));
  });
  expect(Object.keys(commands).sort()).toEqual(tags.sort());
  expect(mayRepeat(path, {tag:"future"}, {source:"codex"})).toBe(false);
  for (const tag of tags) {
    for (const source of ["claude-code", undefined])
      expect(mayRepeat(path, {tag, provider:"claude-code"}, {source})).toBe(tag==="prompt");
  }
  expect(
    Object.entries(commands)
      .filter(([, rule]) => rule === "message")
      .map(([tag]) => tag),
  ).toEqual(["prompt"]);
});

test("old pending requests are checked under the lock before either tab can replay", async () => {
  for (const fields of cases) {
    const journal = new Memory(),
      lock = locks(),
      notices: string[] = [],
      posts: string[] = [];
    const url = (fields.action != null && fields.action !== "") ? "/v1/handoff" : path;
    await journal.add({
      path: url,
      method: "POST",
      headers: [],
      body: JSON.stringify({ ...fields, session, operation }),
      id: "old",
      owner: "me",
      mark,
      lane: JSON.stringify(["me", mark, session]),
    });
    const tab = () =>
      new Delivery(
        "me",
        mark,
        journal,
        async (_, init) => {
          posts.push(textBody(init.body));
          return accepted(textBody(init.body));
        },
        () => true,
        (text) => notices.push(text),
        lock,
      );
    await Promise.all([tab().resume(), tab().resume()]);
    await sleep(15);
    expect(journal.rows).toHaveLength(0);
    expect(posts).toEqual([]);
    expect(notices).toHaveLength(1);
    expect(notices[0]).toContain("not confirmed");
  }
});

for (const provider of ["claude-code", undefined, "future", "codex", "antigravity"]) {
  test(`reload uses the original provider evidence for ${provider ?? "unknown"}`, async () => {
    for (const fields of [...cases, { tag: "prompt", text: "ordinary", action: undefined }]) {
      const journal = new Memory(),
        lock = locks(),
        posts: string[] = [],
        notices: string[] = [];
      const url = (fields.action != null && fields.action !== "") ? "/v1/handoff" : path;
      const staged = { provider: provider ?? "claude-code", account: "other" };
      const body = {
        ...fields,
        session,
        operation,
        ...(fields.tag === "create" ? { provider: staged.provider } : {}),
        ...(fields.tag === "fork" ? { target: staged } : {}),
      };
      let open = true;
      const tab = () =>
        new Delivery(
          "me",
          mark,
          journal,
          async (_, init) => {
            const raw = textBody(init.body);
            if (fieldAt(JSON.parse(raw), "action") === "read")
              return Response.json(
                {
                  available: [],
                  sources: [],
                  revision: 2,
                  applied: 0,
                  resumed: false,
                  target: staged,
                },
                { headers: { "matrix-ledger": mark } },
              );
            posts.push(raw);
            if (posts.length === 1) {
              open = false;
              throw Error("lost reply");
            }
            return accepted(raw);
          },
          () => open,
          (t) => notices.push(t),
          lock,
          () => sleep(1),
        );
      const first = tab();
      first.resends.session = () => provider;
      first.resends.account = () => provider;
      if ((fields.action != null && fields.action !== "")) await first.call(url, post({ session, action: "read" }));
      await first.call(url, post(body));
      open = true;
      await tab().resume();
      await sleep(10);
      const repeat = fields.tag === "prompt" || provider === "codex" || provider === "antigravity";
      expect(posts).toEqual(Array.from({length:repeat ? 2 : 1},()=>JSON.stringify(body)));
      expect(notices.length).toBe(repeat ? 0 : 1);
      expect(journal.rows).toHaveLength(0);
    }
  });
}

test("a Codex source does not authorize a Claude destination or another staged revision", async () => {
  const posts: string[] = [];
  const page = new Delivery(
    "me",
    mark,
    new Memory(),
    async (_, init) => {
      const raw = textBody(init.body);
      if (fieldAt(JSON.parse(raw), "action") === "read")
        return Response.json(
          {
            available: [],
            sources: [],
            revision: 1,
            applied: 0,
            resumed: false,
            target: { provider: "codex", account: "ok" },
          },
          { headers: { "matrix-ledger": mark } },
        );
      posts.push(raw);
      if (posts.length > 3) return accepted(raw);
      return new Response(null, { status: 503 });
    },
    () => true,
    () => {},
    locks(),
    () => sleep(1),
  );
  page.resends.session = () => "codex";
  page.resends.account = (id) => (id === "ok" ? "codex" : "claude-code");
  await page.call("/v1/handoff", post({ session, action: "read" }));
  await page.call(
    "/v1/handoff",
    post({ session, action: "send", operation, revision: 2, text: "send" }),
  );
  await page.call(
    path,
    post({
      session,
      operation,
      tag: "fork",
      source: "n-a",
      target: { provider: "claude-code", account: "other" },
    }),
  );
  await page.call(
    "/accounts/other" + path,
    post({ session, operation, tag: "create", provider: "codex" }),
  );
  expect(posts).toHaveLength(3);
});
