import { expect, test } from "bun:test";
import { browserRequest, browserStream, browsersOffered, withBrowsers } from "./machineBrowser.ts";
import { sessionLogin } from "./sessionLogin.ts";

const list = { session_login: true, accounts: [
  { scope: "one", provider: "codex", machine: "ovh", version: "1", digest: "d", machine_browser: true },
  { scope: "two", provider: "codex", machine: "hawk", version: "1", digest: "d" },
] };
const dataset = { user_id: "person", dataset_id: "data" };
const base = "https://service.invalid/api/provider-accounts/bound-one/browser";
const no = () => Promise.reject(new Error("unexpected"));

test("only an offered account opens its browser, and only for this sign-in", async () => {
  const sent: [string, RequestInit][] = [];
  const call = (path: string, init: RequestInit) => {
    sent.push([path, init]);
    return Promise.resolve(Response.json({ error: { code: "browser_attached" } }, { status: 409 }));
  };
  const ask = (url: string, body?: unknown, raw: unknown = list) => {
    const req = new Request(url, body === undefined ? {} : { method: "POST", body: JSON.stringify(body) });
    return browserRequest(req, new URL(url).pathname, raw, dataset, call);
  };
  const code = async (reply: Promise<Response | undefined>) : Promise<unknown> => (await reply)?.json();
  expect(await code(ask(base.replace("one", "two")))).toEqual({ error: { code: "browser_not_enabled" } });
  expect(await code(ask(base, undefined, { accounts: [] }))).toEqual({ error: { code: "browser_not_enabled" } });
  expect(await code(ask(base + "/open", { dataset: "other", width: 1 }))).toEqual({ error: { code: "dataset_changed" } });
  expect(sent).toEqual([]);
  // The refusal of the service reaches the page unchanged.
  expect(await code(ask(base + "/open", { dataset: "data", width: 720 }))).toEqual({ error: { code: "browser_attached" } });
  await ask(base + "?machine_id=ovh");
  expect(sent.map(([path, init]) => [path, init.method, init.body])).toEqual([
    ["/v1/machine-browser/bound-one/open", "POST", '{"width":720}'],
    ["/v1/machine-browser/bound-one", undefined, undefined],
  ]);
  expect(await ask(base.replace("/browser", "/usage"))).toBeUndefined();
});

test("the picture keeps its query and goes nowhere else", () => {
  const at = (path: string) => browserStream(new URL("wss://service.invalid/api/provider-accounts/" + path), list);
  expect(at("bound-one/browser/stream?incarnation=2&takeover=true"))
    .toBe("wss://service.invalid/v1/machine-browser/bound-one/stream?incarnation=2&takeover=true");
  expect(at("bound-two/browser/stream")).toBeUndefined();
  expect(at("bound-one/browser/open")).toBeUndefined();
});

test("the inventory names the browser of exactly these accounts", async () => {
  const get = new Request("https://service.invalid/api/provider-accounts");
  const store = { getItem: () => null, setItem: () => undefined };
  const inventory = async (raw: unknown) => {
    const reply = await sessionLogin(get, raw, dataset, no, store);
    if (reply == null) throw new Error("no inventory");
    const same = await withBrowsers(raw, reply, no);
    const data: unknown = await same.json();
    return data;
  };
  expect(await inventory(list)).toMatchObject({ machine_browser: "enabled", registry: { accounts: [
    { id: "bound-one", browser_enabled: true }, { id: "bound-two" }] } });
  const off = { ...list, accounts: list.accounts.map(({ machine_browser, ...a }) => {return Object.hasOwn(a,"machine_browser") ? {...a,machine_browser} : a;}) };
  expect(JSON.stringify(await inventory(off))).not.toContain("browser");
  expect(browsersOffered(off)).toBe(false);
});

test("the page lists and deletes what an account without a browser left behind", async () => {
  const profile = { machine_id: "ovh", account_id: "uuid", scope: "three" };
  const raw = { accounts: [], machine_browser_left: true };
  const sent: [string, unknown][] = [];
  const call = (path: string, init: RequestInit) => {
    sent.push([path, init.body]);
    return Promise.resolve(Response.json({ profiles: [profile] }));
  };
  const inventory = () => Response.json({ registry: { accounts: [{ id: "bound-one" }] } });
  const data: unknown = await (await withBrowsers(raw, inventory(), call)).json();
  expect(data).toEqual({ left_browsers: [profile], registry: { accounts: [{ id: "bound-one" }] } });
  // A list that cannot be read hides no account.
  expect(await (await withBrowsers(raw, inventory(), no)).json()).toEqual({ registry: { accounts: [{ id: "bound-one" }] } });
  const path = "/api/provider-accounts/left-browsers/reset";
  const reset = (shown: string) => browserRequest(new Request("https://service.invalid" + path,
    { method: "POST", body: JSON.stringify({ dataset: shown, machine_id: "ovh", account_id: "uuid" }) }), path, raw, dataset, call);
  expect((await reset("other"))?.status).toBe(409);
  expect((await reset("data"))?.status).toBe(200);
  expect(sent).toEqual([["/v1/machine-browser/left", undefined],
    ["/v1/machine-browser/left/reset", '{"machine_id":"ovh","account_id":"uuid"}']]);
});

test("the account-only service lists only offered browsers under stable workspace IDs", async () => {
  const ask = async (path: string, user = "person", method = "GET") =>
    browserRequest(new Request("https://service.invalid" + path, { method }), path,
      list, { ...dataset, user_id: user }, no);
  const read = async (user = "person"): Promise<unknown> => {
    const answer = await ask("/api/browser-index", user);
    expect(answer?.headers.get("cache-control")).toBe("no-store");
    const result: unknown = await answer?.json();
    return result;
  };
  const index = await read();
  expect(index).toEqual({ browsers: [expect.objectContaining({
    origin: "account", id: "7f37b85f-3c83-1ec6-0bfb-658450dde732",
    accounts: [{ id: "bound-one", provider: "codex", label: "one", browser_enabled: true }],
  })] });
  expect(await read()).toEqual(index);
  expect(await read("another")).not.toEqual(index);
  expect(await (await ask("/api/browsers"))?.json()).toMatchObject({gate:"not_enabled", browsers:[]});
  expect(await ask("/api/browsers", "person", "POST")).toBeUndefined();
});
