import { expect, test } from "bun:test";
import { readObject } from "./fixture/inspect.ts";
import { Matrix } from "./line.ts";
import { inspect } from "./paths.ts";
import { sideDraft } from "./promote.ts";
import { Service } from "./service.ts";
import type { Json } from "./wire.ts";

const row = (session: string, more: Json = {}): Json => ({
  session, provider: "codex", project: "demo", title: "Work", created_ms: 1, changed_ms: 2,
  last: 9, activity: "idle", approvals: 0, questions: 0, queued: 0, start: { tag: "ready" }, ...more,
});
const one = { question: "why", answer: "because" };

/** A service that stores what it is asked, or refuses the kinds in `no`. */
async function line(source: Json, no: readonly string[] = []) {
  const asked: Json[] = [];
  const matrix = new Matrix(new Service((path, init) => {
    const body: Json = readObject(init.body);
    if (path === "/v1/repository/explain") {
      asked.push({ tag: "explain" });
      return Promise.resolve(Response.json({ message: "m-7" }));
    }
    if (body["tag"] === "list") return Promise.resolve(Response.json({ tag: "listing", sessions: [source] }));
    if (body["tag"] === "history")
      return Promise.resolve(Response.json({ tag: "record", summary: row(String(body["session"])), items: [] }));
    if (path !== "/v1/commands" && body["tag"] === undefined) return Promise.resolve(new Response("", { status: 404 }));
    asked.push(body);
    const { session, operation } = body;
    return Promise.resolve(Response.json(no.includes(String(body["tag"]))
      ? { tag: "refused", session, operation, reason: "No." }
      : { tag: body["tag"] === "save_draft" ? "stored" : "accepted", session, operation }));
  }));
  await matrix.connect(() => {}, { fork: true, drafts: true, review_explain: true });
  return { matrix, asked };
}

test("the side questions become one draft in the words of the old server", () => {
  expect(sideDraft({ exchanges: [one, { question: "and", answer: "so" }] })).toEqual({
    text: "Side conversation\n\nQuestion: why\n\nAnswer: because\n\nQuestion: and\n\nAnswer: so\n",
  });
  const count = { reason: "Provide between 1 and 64 side exchanges" };
  expect(sideDraft({ exchanges: [] })).toEqual(count);
  expect(sideDraft(undefined)).toEqual(count);
  expect(sideDraft({ exchanges: Array.from({ length: 65 }, () => one) })).toEqual(count);
  expect(sideDraft({ exchanges: [{ question: "why", answer: " " }] })).toHaveProperty("reason");
});

test("a side question becomes a copy with one draft and no prompt", async () => {
  const { matrix, asked } = await line(row("n-a"));
  const made = await matrix.promote("n-a", { exchanges: [one] });
  expect(made.state).toBe("done");
  expect(asked.map((q) => q["tag"])).toEqual(["fork", "save_draft"]);
  // The service takes an operation once in a session.
  expect(new Set(asked.map((q) => q["operation"])).size).toBe(2);
  expect(asked[1]).toMatchObject({ text: "Side conversation\n\nQuestion: why\n\nAnswer: because\n" });
  if (made.state === "done") expect(asked[1]?.["session"]).toBe(made.session);
});

test("a busy session is copied at its last completed turn", async () => {
  const { matrix, asked } = await line(row("n-a", { activity: "busy" }));
  expect((await matrix.promote("n-a", { exchanges: [one] })).state).toBe("done");
  expect(asked.map((q) => q["tag"])).toEqual(["explain", "fork", "save_draft"]);
});

test("a refusal leaves nothing, a lost draft names the copy", async () => {
  const bad = await line(row("n-a"));
  expect((await bad.matrix.promote("n-a", { exchanges: [] })).state).toBe("refused");
  expect(bad.asked).toEqual([]);
  const lost = await line(row("n-a"), ["save_draft"]);
  const made = await lost.matrix.promote("n-a", { exchanges: [one] });
  expect(made.state).toBe("unclear");
  expect("reason" in made ? made.reason : "").toMatch(/^Fork n-\w+ created but the draft could not be saved$/);
});

test("only a new session takes the path", async () => {
  const ask = (path: string, method = "POST") =>
    inspect(new Request("https://matrix.test/api/sessions/" + path, { method }));
  expect(await ask("n-a/btw/promote")).toBe("new");
  expect(await ask("n-a/btw/promote", "GET")).toBe("refused");
  expect(await ask("sess-a/btw/promote")).toBe("old");
});
