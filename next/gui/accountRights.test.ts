import { expect, test } from "bun:test";
import { accountRights, agentUse, markInitiated, rightsPath, withAgentUse } from "./accountRights.ts";

const raw = { settings_agent_use: true, machine_browser_index: true,
  accounts: [{ scope: "one", provider: "codex", machine: "ovh" }] };
const read = async (reply: Response): Promise<unknown> => reply.json();
const base = "https://service.invalid";

function page(answer: () => Response, offer: unknown = raw) {
  const sent: [string, unknown][] = [], told: string[] = [];
  const dataset = { dataset_id: "data" };
  const call = (path: string, init: RequestInit) => {
    sent.push([path, init.body]);
    return Promise.resolve(answer());
  };
  const ask = async (path: string, method = "GET", body?: unknown) => {
    const req = new Request(base + path, { method, ...(body === undefined ? {} : { body: JSON.stringify(body) }) });
    const reply = await accountRights({ req, path, raw: offer, dataset, call, tell: text => told.push(text) });
    return reply === undefined ? undefined : [reply.status, await read(reply)];
  };
  const put = (change: unknown, operation = "op") => ask("/api/provider-accounts", "PUT",
    { operation, dataset: "data", expected_revision: 0, change });
  const load = async (): Promise<unknown> =>
    (await withAgentUse(offer, Response.json({ registry: { revision: 0 } }), dataset, call)).json();
  return { sent, told, ask, put, load };
}

test("the switch follows the service and saves against the revision that was shown", async () => {
  let reply = () => Response.json({ revision: 4, accounts: { one: { use: "deny", closed: false } } });
  const { sent, told, put, load } = page(() => reply());
  expect(await load()).toEqual({ registry: { revision: 0 }, agent_initiated_use: { "bound-one": "deny" } });
  reply = () => Response.json({ revision: 5, accounts: { one: { use: "allow", closed: false } } });
  const change = { type: "set_agent_initiated_use", id: "bound-one", value: "allow" };
  expect(await put(change)).toEqual([200, { status: "committed" }]);
  expect(JSON.parse(String(sent[1]?.[1]))).toEqual({ operation: "op", expected_revision: 4, account: "one", value: "allow" });
  reply = () => Response.json({ error: { code: "revision_conflict" } }, { status: 409 });
  expect(await put(change, "next")).toEqual([409, { error: { code: "revision_conflict" } }]);
  expect(JSON.parse(String(sent[2]?.[1]))).toMatchObject({ expected_revision: 5 });
  expect(told).toEqual([]);
  reply = () => Response.json({ error: { code: "account_unavailable" } }, { status: 422 });
  expect((await put(change, "last"))?.[0]).toBe(422);
  expect(told).toHaveLength(1);
});

test("an older release shows no switch and is not asked", async () => {
  const { sent, put, load, ask } = page(() => Response.json({}), { accounts: [] });
  expect(await load()).toEqual({ registry: { revision: 0 } });
  expect((await put({ type: "set_agent_initiated_use", id: "bound-one", value: "deny" }))?.[0]).toBe(422);
  expect(await ask("/api/browsers")).toBeUndefined();
  expect(await ask("/api/browser-index")).toBeUndefined();
  expect(sent).toEqual([]);
});

test("what the service has no notion of is refused with its reason and never sent", async () => {
  const { sent, told, ask, put } = page(() => Response.json({}));
  const code = async (reply: Promise<unknown>) => JSON.stringify(await reply);
  expect(await code(put({ type: "rename", id: "bound-one", label: "x" }))).toContain('[422,{"error":{"code":"account_unavailable"');
  expect(await code(put({ type: "set_browser_share", member: { account_id: "bound-one" }, share_id: null })))
    .toContain('[422,{"error":{"code":"invalid_browser_share"');
  for (const path of ["/api/usage/codex/reset", "/api/provider-accounts/bound-one/usage/reset"])
    expect(await code(ask(path, "POST", {}))).toContain('[409,{"error":{"code":"reset_failed"');
  for (const path of ["/api/provider-accounts/bound-one/revocation", "/api/provider-accounts/bound-one/revocation/reconcile"])
    expect(await code(ask(path, "POST", {}))).toContain('[409,{"error":{"code":"account_removal_unavailable"');
  expect(await code(ask("/api/browsers", "POST", {}))).toContain('[409,{"error":{"code":"standalone_browser_disabled"');
  expect(sent).toEqual([]);
  expect(told).toHaveLength(7);
  expect(rightsPath("/api/provider-accounts/left-browsers/reset")).toBe(false);
  expect(rightsPath("/api/provider-accounts/bound-one/browser/open")).toBe(false);
});

const SPENT = "/api/provider-accounts/bound-one/usage/reset";
const sure = { confirm: "confirm", expected_credit_id: "c-1" };
const able = { ...raw, settings_reset: true };

test("a confirmed reset is sent once to its own account and only its exact end is passed on", async () => {
  const replies: [number, unknown, number, string][] = [
    [200, { outcome: "reset", credit_id: "c-1" }, 200, "reset"],
    [429, { error: { code: "usage_reset_paced", retry_after_ms: 5000 } }, 429, "usage_reset_paced"],
    [422, { error: { code: "reset_credit_changed" } }, 409, "reset_failed"],
    // A word that this page does not know proves nothing.
    [422, { error: { code: "something_new" } }, 409, "reset_outcome_unknown"],
    [409, { error: { code: "reset_outcome_unknown" } }, 409, "reset_outcome_unknown"],
    [503, {}, 409, "reset_outcome_unknown"],
  ];
  for (const [status, body, shown, word] of replies) {
    const { sent, ask } = page(() => Response.json(body, { status }), able);
    const reply = await ask(SPENT, "POST", sure);
    expect(reply?.[0]).toBe(shown);
    expect(JSON.stringify(reply)).toContain(word);
    expect(sent).toEqual([["/v1/settings/resets/one", JSON.stringify(sure)]]);
  }
});

test("a reset of no account and a timer for one are refused and never sent", async () => {
  const { sent, told, ask } = page(() => Response.json({}), able);
  expect(JSON.stringify(await ask("/api/usage/openai/reset", "POST", sure))).toContain("reset_failed");
  for (const method of ["PUT", "DELETE"])
    expect(JSON.stringify(await ask(SPENT + "/schedule", method, {}))).toContain("reset_schedule_unavailable");
  expect(sent).toEqual([]);
  expect(told).toHaveLength(3);
});

test("the sidebar lists the browsers of accounts and offers no general one", async () => {
  const id = "11111111-1111-4111-8111-111111111111";
  const { ask, told } = page(() => Response.json({ browsers: [{ id, account: "bound-one", machines: [], state: null }] }));
  expect(await ask("/api/browsers")).toMatchObject([200, { gate: "not_enabled", limit: 0, browsers: [] }]);
  expect(await ask("/api/browser-index")).toMatchObject([200, { browsers: [{ origin: "account", id, machines: [],
    accounts: [{ id: "bound-one", provider: "codex", browser_enabled: true }] }] }]);
  expect(told).toEqual([]);
});

test("the owner sees which agents only the owner starts", async () => {
  const call = () => Promise.resolve(Response.json({ revision: 1,
    accounts: { one: { use: "deny", closed: false }, two: { use: "allow", closed: false } } }));
  const list = [{ account_id: "bound-one" }, { account_id: "two" }, { account_id: null }];
  const marked = markInitiated(list, await agentUse(raw, call));
  expect(marked.map(a => a["agent_initiated"])).toEqual([false, true, true]);
  expect(markInitiated(list, await agentUse({}, call))).toBe(list);
});
