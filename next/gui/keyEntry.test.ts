import { expect, test } from "bun:test";
import { fieldAt, readObject } from "./fixture/inspect.ts";
import type { Observed } from "./holds.ts";
import { keyEntry } from "./keyEntry.ts";
import { catalog } from "./providerMarks.ts";

const SECRET = "synthetic-key-never-a-real-one";
const ADDRESS: Readonly<Record<string, string>> = {
  "matrix-pi-openai": "https://platform.openai.com/api-keys",
  "matrix-pi-deepseek": "https://platform.deepseek.com/api_keys",
  "codex-deepseek": "https://platform.deepseek.com/api_keys",
  "deepseek-harness": "https://platform.deepseek.com/api_keys",
  "claude-deepseek": "https://platform.deepseek.com/api_keys",
};
const offered = (provider: string) => ({
  settings_providers: true, settings_login: true,
  accounts: [{ provider, scope: "paid", machine: "one" }],
});
interface Sent {
  readonly tag: unknown; readonly operation: unknown; readonly request_id: unknown; readonly code: unknown;
  /** Never kept in the browser, and alive after the page. */
  readonly direct?: boolean; readonly keepalive?: boolean;
}
const commandOf = (body: unknown): Sent => {
  const { tag, operation, request_id, code } = readObject(body);
  return { tag, operation, request_id, code };
};
type Answer = (sent: Sent) => Response;
const view = (request: string, state: string, more: Record<string, unknown> = {}) => Response.json({
  owner: "new", brake_unseen: false, holds: [], login_confirmed: false,
  login: { request_id: request, state, generation: 1, expires_at_ms: 0, ...more },
});
const asks = (provider: string, request: string) => view(request, "sent", {
  verification_url: ADDRESS[provider], input_required: true, expires_at_ms: Date.now() + 60_000,
});

async function enter(provider: string, answer: Answer, body: unknown = { method: "api-key", secret: SECRET }, raw: unknown = offered(provider), page = new EventTarget()) {
  const sent: Sent[] = [];
  const reply = await keyEntry(
    new Request("https://fixture.invalid/api/provider-accounts/bound-paid/credentials", { method: "POST", body: JSON.stringify(body) }),
    raw,
    async (url, init) => {
      expect(url).toBe("/v1/account/paid");
      const headers = new Headers(init.headers);
      expect(headers.get("x-matrix-account")).toBe("paid");
      expect(headers.has("x-matrix-provider-digest")).toBe(false);
      const observed: Observed = init;
      const command = { ...commandOf(init.body), direct: observed.direct === true, keepalive: init.keepalive === true };
      sent.push(command);
      return answer(command);
    },
    async () => {},
    page,
  );
  const text = reply === undefined ? "" : await reply.text();
  expect(text).not.toContain(SECRET);
  return { status: reply?.status, text, sent };
}

test.each(Object.keys(ADDRESS))("a person's %s key is sent once, in the operation that asked for it", async (provider) => {
  const { status, sent } = await enter(provider, (c) =>
    c.tag === "begin_login" ? asks(provider, String(c.operation)) : view(String(c.request_id), "completed"));
  expect(status).toBe(204);
  expect(sent.map((c) => c.tag)).toEqual(["begin_login", "submit_login_code"]);
  expect(sent[1]?.request_id).toBe(sent[0]?.operation);
  expect(sent[1]?.code).toBe(SECRET);
});

test("a lost answer is read back and the key is never submitted again", async () => {
  for (const [state, expected] of [["completed", 204], ["sent", 503]] as const) {
    const { status, text, sent } = await enter("matrix-pi-deepseek", (c) => {
      if (c.tag === "begin_login") return asks("matrix-pi-deepseek", String(c.operation));
      if (c.tag === "submit_login_code") throw new Error(SECRET);
      return view(String(c.request_id), state);
    });
    expect(status).toBe(expected);
    expect(sent.filter((c) => c.tag === "submit_login_code")).toHaveLength(1);
    expect(sent.filter((c) => c.tag === "begin_login")).toHaveLength(1);
    expect(sent.at(-1)).toMatchObject({ tag: "login_status", request_id: sent[0]?.operation });
    if (expected === 503) expect(text).toContain("key_unconfirmed");
  }
});

test("without a matching request nothing receives the key", async () => {
  const other = (c: Sent) => view(String(c.operation), "sent", {
    verification_url: "https://example.test/api-keys", input_required: true, expires_at_ms: Date.now() + 60_000 });
  for (const answer of [other, () => asks("matrix-pi-openai", "someone-else"),
    (): Response => { throw new Error("offline"); }]) {
    const { status, sent } = await enter("matrix-pi-openai", answer);
    expect(status).toBe(409);
    // What may have been opened is ended.
    expect(sent.map((c) => c.tag)).toEqual(["begin_login", "cancel_login"]);
    expect(sent[1]?.request_id).toBe(sent[0]?.operation);
  }
  const { status, sent } = await enter("matrix-pi-openai", () => new Response(null, { status: 409 }));
  expect(status).toBe(409);
  expect(sent.map((c) => c.tag)).toEqual(["begin_login"]);
});

test("a page that closes before the key leaves ends its request", async () => {
  const page = new EventTarget();
  const { sent } = await enter("matrix-pi-deepseek", (c) => {
    if (c.tag === "begin_login") {
      page.dispatchEvent(new Event("pagehide"));
      throw new Error("closed");
    }
    return new Response(null, { status: 409 });
  }, undefined, undefined, page);
  expect(sent[1]).toMatchObject({ tag: "cancel_login", request_id: sent[0]?.operation, direct: true, keepalive: true });
  // From the key on, its end decides. Closing takes nothing back.
  const late = await enter("matrix-pi-deepseek", (c) => {
    if (c.tag === "begin_login") return asks("matrix-pi-deepseek", String(c.operation));
    page.dispatchEvent(new Event("pagehide"));
    return view(String(c.request_id), "completed");
  }, undefined, undefined, page);
  expect(late.status).toBe(204);
  expect(late.sent.map((c) => c.tag)).toEqual(["begin_login", "submit_login_code"]);
});

test("a begin that the closing page cuts is still ended", async () => {
  // WebKit ends the requests of a page before it says that the page goes, so
  // only a request that outlives the page arrives after that.
  const { sent } = await enter("matrix-pi-deepseek", (c): Response => {
    if (c.tag === "begin_login") throw new Error("cut");
    return new Response(null, { status: 409 });
  });
  expect(sent.map((c) => c.tag)).toEqual(["begin_login", "cancel_login"]);
  expect(sent[1]).toMatchObject({ request_id: sent[0]?.operation, direct: true, keepalive: true });
});

test("the browser keeps no key entry to open later", async () => {
  const { sent } = await enter("deepseek-harness", (c) =>
    c.tag === "begin_login" ? asks("deepseek-harness", String(c.operation)) : view(String(c.request_id), "completed"));
  expect(sent[0]).toMatchObject({ tag: "begin_login", direct: true });
});

test("a refused key is reported as not saved", async () => {
  const { status, text, sent } = await enter("codex-deepseek", (c) =>
    c.tag === "begin_login" ? asks("codex-deepseek", String(c.operation)) : new Response(null, { status: 409 }));
  expect(status).toBe(409);
  expect(text).not.toContain("key_unconfirmed");
  expect(sent.map((c) => c.tag)).toEqual(["begin_login", "submit_login_code", "cancel_login"]);
  expect(sent[2]?.request_id).toBe(sent[0]?.operation);
});

test("only a whole key of a key account with open sign-in reaches the service", async () => {
  const none = (): never => { throw new Error("no request expected"); };
  for (const secret of ["", "  ", "two\nlines", "with space", "k".repeat(4097), 7]) {
    const r = await enter("matrix-pi-openai", none, { method: "api-key", secret });
    expect(r.status).toBe(400);
    expect(r.text).toContain("invalid_secret");
  }
  expect((await enter("matrix-pi-openai", none, { method: "other", secret: SECRET })).status).toBe(409);
  for (const raw of [offered("grok"), offered("codex"), { ...offered("matrix-pi-openai"), settings_login: false },
    { ...offered("matrix-pi-openai"), accounts: [] },
    { ...offered("matrix-pi-openai"), accounts: [{ provider: "matrix-pi-openai", scope: "paid", machine: "two", account: "first" }] }]) {
    const r = await enter("matrix-pi-openai", none, undefined, raw);
    expect(r.status).toBe(409);
    expect(r.sent).toEqual([]);
  }
  expect(await keyEntry(new Request("https://fixture.invalid/api/provider-accounts"), offered("grok"), none)).toBeUndefined();
});

test("the key field opens only for a key account while sign-in is open", () => {
  const methods = (provider: string, change = {}) => catalog({ ...offered(provider), ...change })
    .flatMap((row) => {
      expect(fieldAt(row, "manifest", "authentication", "required")).toBe(false);
      return fieldAt(row, "manifest", "authentication", "methods");
    });
  for (const provider of Object.keys(ADDRESS)) {
    expect(methods(provider)).toMatchObject([{ id: "api-key", flow: "secret_input" }]);
    expect(methods(provider, { settings_login: false })).toEqual([]);
  }
  for (const provider of ["grok", "codex", "antigravity", "claude-code"]) expect(methods(provider)).toEqual([]);
});
