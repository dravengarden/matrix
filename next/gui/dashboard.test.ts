import { matcher, fieldAt, readObject, objects } from "./fixture/inspect.ts";
import { isTruthy } from "./truth.ts";
import { test, expect } from "bun:test";
import { dashboard } from "./dashboard.ts";
import { machines } from "./placements.ts";
const dataset = { user_id: "person", dataset_id: "fixture" };
const raw = {
  settings_providers: true,
  settings_usage: true,
  settings_machines: true,
  settings_about: true,
  accounts: [{ scope: "personal", machine: "work", provider: "codex" }],
  projects: [{ name: "p", machine: "work" }],
};
const row = {
  label: "personal",
  provider: "codex",
  primary: true,
  signed_in: true,
  generation: 3,
  holds: ["Usage limit"],
  pending: false,
  uncertain: false,
  can_login: false,
  can_logout: false,
};
const api = "/api/provider-accounts";
test("only the named worker reading crosses the old account boundary", async () => {
  const called: string[] = [];
  const call = async (path: string) => {
    called.push(path);
    if (path === "/v1/settings/providers") return Response.json({ providers: [row] });
    if (path === "/v1/settings/usage")
      return Response.json({
        usage: [{ label: "personal", turn: { read_ms: 1000, total: 24, cached: 12 } }],
      });
    throw Error(path);
  };
  const read = async (path: string) =>
    dashboard(new Request("https://example.test" + path), path, raw, dataset, call);
  expect(await (await read(api))?.json()).toMatchObject({
    dataset,
    registry: { accounts: [{ id: "bound-personal", label: "personal" }] },
    account_controls: { accounts: [{ state: "needs_attention", reason: "On hold · Usage limit" }] },
  });
  expect(await (await read(api + "/usage"))?.json()).toMatchObject({
    accounts: [
      {
        account_id: "bound-personal",
        signed_in: true,
        message: "On hold · Usage limit · 24 tokens · 12 cached · Read 1970-01-01T00:00:01.000Z · Only turns recorded since accounting began for this sign-in · Today uses UTC",
      },
    ],
  });
  expect(await (await read("/api/usage"))?.json()).toMatchObject({ providers: [] });
  expect(called).toEqual([
    "/v1/settings/providers",
    "/v1/settings/providers",
    "/v1/settings/usage",
  ]);
});
test("machine presence and capacity follow the service without changing projects", () => {
  const rows = machines({
    ...raw,
    machine_rows: [
      { machine: "work", connected: false, used: 1, maximum: 2, since_ms: 100, version: "2.1" },
    ],
  });
  expect(rows).toMatchObject([
    {
      id: "work",
      connected: false,
      status: "offline",
      schedulable: false,
      active_sessions: 1,
      capacity: { max_sessions: 2 },
      components: [{ version: "2.1" }],
      workspaces: [{ id: "p" }],
    },
  ]);
});
test("a closed offer makes no request and an ambiguous registry fails closed", async () => {
  const request = new Request("https://example.test" + api);
  expect(
    await dashboard(request, api, {}, dataset, async () => {
      throw Error("unexpected read");
    }),
  ).toBeUndefined();
  await expect(
    dashboard(request, api, raw, dataset, async () => Response.json({ providers: [row, row] })),
  ).rejects.toThrow();
});
import { resources } from "./resources.ts";
test("the resource directory pages through real accounts and omits private hold data", async () => {
  const signal = new AbortController().signal;
  const query = (q: unknown) =>
    resources(
      q,
      raw,
      async (path) =>
        Response.json(
          path.endsWith("/usage")
            ? { usage: [] }
            : {
                providers: [
                  { ...row, release: [{ id: "1", reason: "internal", releasable: true }] },
                  { ...row, label: "other" },
                ],
              },
        ),
      signal,
    );
  const list = await query({ from: "account", take: 1 });
  const data: unknown = await list.json();
  expect(data).toMatchObject({
    items: [{ ref: "account:personal", state: "On hold · Usage limit" }],
    next: "1",
  });
  expect(JSON.stringify(data)).not.toContain("internal");
  expect(await (await query({ from: "account", cursor: "1" })).json()).toMatchObject({
    items: [{ ref: "account:other" }],
  });
  expect(await (await query({ ref: "account:other" })).json()).toMatchObject({ name: "other" });
  expect(await (await query({ ref: "account:unknown" })).json()).toEqual({ error: "not_found" });
});
test("about reads only complete nonnegative service counters", async () => {
  const path = "/api/metrics";
  const fetchMetrics = (data: unknown) =>
    dashboard(new Request("https://example.test" + path), path, raw, dataset, async (route) => {
      expect(route).toBe("/v1/settings/metrics");
      return Response.json(data);
    });
  const counters = {
    events_rows: 44,
    sessions_deleted: 1,
    sessions_live: 4,
    daemon_rss_bytes: 99,
    db_bytes: 2000,
  };
  const result: unknown = await (await fetchMetrics({ ...counters, internal: "private" }))?.json();
  expect(result).toMatchObject(counters);
  expect(result).not.toHaveProperty("internal");
  await expect(fetchMetrics({ ...counters, db_bytes: -1 })).rejects.toThrow();
  await expect(fetchMetrics({})).rejects.toThrow();
});
test("clear only releases the displayed single hold, never a renewed or ambiguous one", async () => {
  const path = api + "/bound-personal/controls";
  const release = { id: "71", reason: "usage_limit", releasable: true };
  const read = async (holds = [release]) =>
    Response.json({ providers: [{ ...row, release: holds }] });
  const original = globalThis.fetch;
  const sent: unknown[] = [];
  globalThis.fetch = Object.assign(async (url: Parameters<typeof fetch>[0], init?: RequestInit) => {
    sent.push([url, readObject(init?.body)]);
    return Response.json({ owner: "new", login_confirmed: true, brake_unseen: false, holds: [] });
  }, {preconnect:globalThis.fetch.preconnect.bind(globalThis.fetch)});
  try {
    const view = await dashboard(new Request("https://example.test" + api), api, raw, dataset, () =>
      read(),
    );
    const revision: unknown = fieldAt(await view?.json(), "account_controls", "accounts", 0, "revision");
    expect(revision).toBe(71);
    const clear = (items = [release], action = "clear") =>
      dashboard(
        new Request("https://example.test" + path, {
          method: "POST",
          body: JSON.stringify({ action, expected_revision: revision }),
        }),
        path,
        raw,
        dataset,
        () => read(items),
      );
    const renewed = { ...release, id: "72" };
    for (const items of [[renewed], [release, renewed], [{ ...release, releasable: false }], []])
      expect((await clear(items))?.status).toBe(409);
    expect((await clear([release], "block"))?.status).toBe(409);
    expect((await clear([{ ...release, reason: "policy_violation" }]))?.status).toBe(409);
    expect((await clear())?.status).toBe(204);
    expect((await clear())?.status).toBe(409);
    expect(sent).toEqual([["/v1/account", { tag: "release", id: "71", reason: "usage_limit" }]]);
  } finally {
    globalThis.fetch = original;
  }
});
test("one sign-in ends on every Machine, and the card names who did not confirm", async () => {
  const path = api + "/bound-personal/controls";
  const sent: unknown[] = [];
  let current: Record<string, unknown> = { ...row, holds: [], can_logout: true, sign_out: {} };
  const call = async (url: string, init?: RequestInit) => {
    if (url === "/v1/settings/providers") return Response.json({ providers: [current] });
    sent.push([url, readObject(init?.body)]);
    return Response.json({ owner: "new", login_confirmed: false, brake_unseen: false, holds: [] });
  };
  const control = async () => {
    const view = await dashboard(new Request("https://example.test" + api), api, raw, dataset, call);
    return fieldAt(await view?.json(), "account_controls", "accounts", 0);
  };
  const press = (body: unknown) =>
    dashboard(new Request("https://example.test" + path, { method: "POST", body: JSON.stringify(body) }), path, raw, dataset, call);
  expect(await control()).toMatchObject({ supports_logout: true, shared_sign_in: true });
  expect(await control()).not.toHaveProperty("logout");
  expect((await press({ action: "logout" }))?.status).toBe(409);
  expect((await press({ action: "logout", confirm: true }))?.status).toBe(204);
  expect(sent).toEqual([["/v1/account", { tag: "logout", operation: matcher(expect.any(String)), generation: 3 }]]);
  current = { ...current, signed_in: false, can_logout: false, sign_out: { waiting: ["work"] } };
  expect((await press({ action: "logout", confirm: true }))?.status).toBe(409);
  expect(await control()).toMatchObject({ supports_logout: false,
    logout: { state: "pending", targets: [{ machine_id: "work", state: "pending" }] } });
  current = { ...current, sign_out: { waiting: [] } };
  expect(fieldAt(await control(), "logout")).toMatchObject({ state: "signed_out", targets: [] });
  // Signed in, and a Machine that lost its place still has a copy.
  current = { ...current, signed_in: true, can_logout: true, sign_out: { waiting: ["work"] } };
  expect(await control()).toMatchObject({ supports_logout: true,
    logout: { state: "removing", targets: [{ machine_id: "work", state: "pending" }] } });
  // Without one sign-in nothing is new on the card.
  current = { ...row, can_logout: true };
  expect(await control()).not.toHaveProperty("shared_sign_in");
  expect(sent).toHaveLength(1);
});
test("layout edits stay with this dataset and leave skill preferences untouched", async () => {
  const path = "/api/preferences";
  const rawLayout = { ...raw, settings_layout: true };
  const input = {
    operation: "attempt",
    expected_revision: 0,
    changes: { machine_order: ["work"] },
  };
  const saved = { scope: "about", revision: 1, values: input.changes };
  const calls: string[] = [];
  const put = (scope: string, datasetId: string) =>
    dashboard(
      new Request("https://example.test" + path, {
        method: "PUT",
        headers: { "x-cowboy-dataset": datasetId },
        body: JSON.stringify({ scope, ...input }),
      }),
      path,
      rawLayout,
      dataset,
      async (url, init) => {
        calls.push(url);
        expect(readObject(init?.body)).toEqual(input);
        return Response.json({ preferences: saved });
      },
    );
  expect(await put("skills", "fixture")).toBeUndefined();
  expect((await put("about", "different"))?.status).toBe(409);
  expect((await put("about", "fixture"))?.status).toBe(200);
  expect(calls).toEqual(["/v1/settings/layout"]);
  const get = path + "/about";
  const read = await dashboard(
    new Request("https://example.test" + get),
    get,
    rawLayout,
    dataset,
    async () => Response.json({ preferences: saved }),
  );
  expect(await read?.json()).toMatchObject({ preferences: saved });
});

const renewalRead = "/api/preferences/context_rollover";
const renewal = (raw: unknown, call: (path: string, init: RequestInit) => Promise<Response>) =>
  (path: string, init?: RequestInit) =>
    dashboard(new Request("https://example.test" + path, init), path, raw, dataset, call);
const renewalEdit = (id: string, changes: unknown = { enabled: true }, scope = "context_rollover"): RequestInit => ({
  method: "PUT",
  headers: { "x-cowboy-dataset": id },
  body: JSON.stringify({ scope, operation: "enable", expected_revision: 0, changes }),
});

test("a service without renewal reads as off and cannot enable it", async () => {
  const request = renewal({ settings_agents: true }, async (path) => {
    throw Error("Unexpected service request " + path);
  });
  const snapshot = {
    dataset,
    preferences: {
      scope: "context_rollover",
      revision: 0,
      values: { enabled: false, min_context_tokens: 80_000, idle_minutes: {} },
    },
    providers: [],
  };
  expect(await (await request(renewalRead))?.json()).toEqual(snapshot);
  expect(await request("/api/preferences", renewalEdit(dataset.dataset_id, {}, "skills"))).toBeUndefined();
  expect(await (await request("/api/preferences", renewalEdit("stale")))?.json()).toEqual({ error: { code: "dataset_changed" } });
  const refused = await request("/api/preferences", renewalEdit(dataset.dataset_id));
  expect(refused?.status).toBe(409);
  expect(await refused?.json()).toEqual({ error: { code: "This service does not renew prompt caches" } });
  expect(await (await request(renewalRead))?.json()).toEqual(snapshot);
  // The list that names the offers never came, and the service has no such route.
  const late = renewal(undefined, async () => new Response(null, { status: 404 }));
  expect(await (await late(renewalRead))?.json()).toEqual(snapshot);
});

test("renewal settings are read and saved also before the list of offers", async () => {
  const saved = {
    preferences: { scope: "context_rollover", revision: 4, values: { enabled: true, min_context_tokens: 80_000, idle_minutes: { antigravity: 60, codex: 240 } } },
    providers: [{ id: "codex", name: "Codex", builtin_idle_minutes: 240 }],
  };
  for (const raw of [undefined, { cache_renewal: true }]) {
    const asked: [string, unknown][] = [];
    const request = renewal(raw, async (path, init) => {
      asked.push([path, typeof init.body === "string" ? JSON.parse(init.body) : undefined]);
      return Response.json(saved);
    });
    expect(await (await request(renewalRead))?.json()).toEqual({ dataset, ...saved });
    if (raw === undefined) continue;
    const changes = { idle_minutes: { codex: 300 } };
    expect((await request("/api/preferences", renewalEdit(dataset.dataset_id, changes)))?.status).toBe(200);
    expect((await request("/api/preferences", renewalEdit("stale", changes)))?.status).toBe(409);
    expect(asked).toEqual([
      ["/v1/settings/cache", undefined],
      ["/v1/settings/cache", { operation: "enable", expected_revision: 0, changes }],
    ]);
  }
  // A service that is busy is not one without the offer.
  const busy = renewal(undefined, async () => new Response(null, { status: 503 }));
  expect((await busy(renewalRead))?.status).toBe(503);
});

import { Matrix } from "./line.ts";
import { Service } from "./service.ts";

test("catalog and project refreshes preserve the last capacity report until the offer closes", async () => {
  const matrix = new Matrix(new Service(async () => Response.json({ tag: "listing", sessions: [] })));
  let latest: unknown;
  await matrix.connect(message => {
    if (message["type"] === "machines") latest = message["machines"];
  }, raw);
  matrix.offer({ ...raw, machine_rows: [
    { machine: "work", connected: true, used: 2, maximum: 4, since_ms: 1 },
  ] });
  matrix.offer({ ...raw, extensionMachines: { work: { targets: {}, plugins: [] } } });
  matrix.offer(raw);
  expect(latest).toMatchObject([{ active_sessions: 2, capacity: { max_sessions: 4 } }]);
  matrix.offer({ ...raw, settings_machines: false });
  matrix.offer(raw);
  expect(latest).toMatchObject([{ active_sessions: "—", capacity: { max_sessions: "—" } }]);
});

test("account totals distinguish an absent cache counter from a measured zero", async () => {
  const full = { turns: 2, measured: 2, hits_known: 2, input: 20, output: 8, covered_input: 20, cached: 6 };
  const partial = { ...full, turns: 4, hits_known: 0, covered_input: 0, cached: 0 };
  const observed = { at: 4000000000, today: full, day: full, week: partial, month: partial };
  const call = async (path: string, init: RequestInit) => {
    if (path === "/v1/settings/providers") return Response.json({ providers: [row] });
    expect(path).toBe("/v1/settings/usage");
    expect(new Headers(init.headers).get("matrix-reads")).toBe("observed:personal");
    return Response.json({ usage: [{ label: "personal", observed }] });
  };
  const read = async (path: string, method = "GET") => {
    const req = new Request("https://example.test" + path, { method });
    return dashboard(req, new URL(req.url).pathname, raw, dataset, call);
  };
  const account = api + "/bound-personal/";
  const identity: unknown = await (await read(account + "identity-usage"))?.json();
  expect(fieldAt(identity, "all", "today")).toEqual({ turns: 2, input: 20, output: 8, cache_share_pct: 30 });
  expect(fieldAt(identity, "all", "days_7")).toEqual({ turns: 4 });
  expect(await (await read(account + "cache-metrics?window=24h"))?.json()).toMatchObject({
    totals: { cached_input_share: 0.3, uncached_input_tokens: 14 },
  });
  expect(await (await read(account + "cache-metrics?window=7d"))?.json()).toMatchObject({
    totals: { cached_input_share: null, cached_read_tokens: null },
  });
  expect(await (await read("/api/supply/overview"))?.json()).toMatchObject({
    accounts: [{ account_id: "bound-personal", ready: false }], offerings: [],
  });
  expect((await read("/api/usage?wait=false", "POST"))?.status).toBe(409);
});

test("only manual Codex refresh asks a worker and a missing window stays unknown", async () => {
  const posts: string[] = [];
  const choice = { ...raw, settings_quota: true, accounts: [...raw.accounts,
    ...["claude-code", "antigravity", "matrix-pi-openai", "codex-deepseek"].map(provider =>
      ({ provider, scope: provider, machine: "work" }))] };
  const read = (path: string, method = "GET") =>
    dashboard(new Request("https://example.test" + path, { method }), path, choice, dataset,
      async (url, init) => {
        if (init.method === "POST") {
          posts.push(url);
          return new Response(null, { status: 409 });
        }
        if (url.endsWith("providers")) return Response.json({ providers: [row] });
        expect(new Headers(init.headers).get("matrix-reads")).toBe("windows");
        return Response.json({ usage: [{ label: "personal", quota: { read_ms: 12, week: { used: 10 } } }] });
      });
  const report: unknown = await (await read(api + "/usage"))?.json();
  expect(fieldAt(report, "accounts", 0, "usage")).toEqual({ provider:"openai", status:"available", source:"worker", observed_at_ms:12,
    rate_limits: { rateLimits: { secondary: { usedPercent:10, windowDurationMins:10080 } } } });
  for (const a of choice.accounts.slice(1)) await read(api + "/bound-" + a.scope + "/usage","POST");
  expect(posts).toEqual([]);
  expect(await (await read("/api/usage","POST"))?.text()).toContain("No Machine could be asked");
  expect(posts).toEqual(["/v1/settings/usage/personal"]);
});

test("Google limits show as named windows and say why a reading failed and carry its schedule", async () => {
  const google = { ...row, label: "studio", provider: "antigravity" };
  const choice = { ...raw, settings_quota: true, settings_limits: true, accounts: [...raw.accounts,
    { provider: "antigravity", scope: "studio", machine: "work" },
    { provider: "claude-code", scope: "never", machine: "work" }] };
  const posts: string[] = [];
  let answer = () => new Response(null, { status: 204 });
  let limits: unknown = [
    { id: "0000-gemini-models", name: "Gemini models", used: 3, reset: 1798550000, minutes: 300 },
    { id: "0001-gemini-models", name: "Gemini models", used: 41, minutes: 10080 },
  ];
  let refresh: unknown;
  const read = (path: string, method = "GET", offers: unknown = choice) =>
    dashboard(new Request("https://example.test" + path, { method }), path, offers, dataset,
      async (url, init) => {
        if (init.method === "POST") { posts.push(url); return answer(); }
        if (url.endsWith("providers")) return Response.json({ providers: [row, google] });
        expect(new Headers(init.headers).get("matrix-quota")).toBe("limits");
        return Response.json({ usage: [{ label: "personal" },
          ...(isTruthy(limits) || isTruthy(refresh) ? [{ label: "studio", ...(isTruthy(limits) ? { quota: { read_ms: 12, limits } } : {}), refresh }] : [])] });
      });
  const usage = async (offers: unknown = choice) =>
    fieldAt(await (await read(api + "/usage", "GET", offers))?.json(), "accounts", 1);
  const shown: unknown = await usage();
  expect(shown).toMatchObject({ provider_id: "antigravity", available: true });
  // The buckets of the old service, which the page names and counts down.
  expect(fieldAt(shown, "usage")).toEqual({ provider: "antigravity", status: "available", source: "machine", observed_at_ms: 12,
    rate_limits: { rateLimitsByLimitId: {
      "0000-gemini-models": { limitName: "Gemini models", primary: { usedPercent: 3, resetsAt: 1798550000, windowDurationMins: 300 } },
      "0001-gemini-models": { limitName: "Gemini models", primary: { usedPercent: 41, windowDurationMins: 10080 } },
    } } });
  google.holds = [];
  refresh = { last_ms: 100, next_ms: 300_100, busy: true, failed: "throttled" };
  expect(await usage()).toMatchObject({
    refreshing: true, reason: "native_usage_throttled",
    message: "The Provider asked Matrix to slow down. Usage will refresh later.",
    usage: { observed_at_ms: 12, refresh: { last_attempt_at_ms: 100, manual_refresh_after_ms: 300_100,
      next_auto_refresh_at_ms: 300_100, stale: true } },
  });
  limits = undefined;
  expect(await usage()).toMatchObject({ reason: "native_usage_throttled" });
  expect(fieldAt(await usage(), "usage")).toBeUndefined();
  expect(posts).toEqual([]);

  const press = async (offers: unknown = choice) =>
    read(api + "/bound-studio/usage", "POST", offers);
  expect((await press())?.status).toBe(204);
  expect(posts).toEqual(["/v1/settings/limits/studio"]);
  for (const [status, body, text] of [
    [502, "throttled", "Google asked to slow down."],
    [502, "authentication_required", "Google asks for a new sign-in."],
    [502, "on_hold", "The account went on hold. Google was not asked."],
    [502, "<private text>", "No new reading confirmed."],
    [502, "toString", "No new reading confirmed."],
    [409, "", "Account on hold or Machine unavailable."],
  ] as const) {
    answer = () => new Response(body, { status });
    const refused = await press();
    expect(refused?.status).toBe(409);
    expect(await refused?.text()).toBe("studio · " + text + " Last reading kept.");
  }
  // Asked a short time ago: the stored reading stays, without a complaint.
  answer = () => new Response(null, { status: 429 });
  expect((await press())?.status).toBe(204);
  posts.length = 0;
  answer = () => new Response(null, { status: 204 });
  await read("/api/usage", "POST");
  expect(posts.toSorted()).toEqual(["/v1/settings/limits/studio", "/v1/settings/usage/personal"]);
  // An older service has no such reading and is not asked for one.
  posts.length = 0;
  expect((await press({ ...choice, settings_limits: undefined }))?.status).toBe(409);
  await read(api + "/bound-never/usage", "POST");
  expect(posts).toEqual([]);
});

test("a transient activity failure holds off other readers, but a refusal ends the attempt", async () => {
  const session = "n-task";
  const summary = {
    session, title: "test", created_ms: 1, changed_ms: 2, activity: "idle", approvals: 0,
    questions: 0, queued: 0, last: 0, provider: "codex", project: "demo", start: { tag: "ready" },
    worker: { state: "available", attempt_id: "first" },
  };
  const matrix = new Matrix(new Service(async (_, init) => Response.json(
    readObject(init?.body)["tag"] === "list" ? { tag: "listing", sessions: [summary] }
      : { tag: "record", summary, items: [], queue: { prompts: [] } },
  )));
  await matrix.connect(() => {});
  let reads = 0;
  const poll = () => matrix.activityRead(session, async () => {
    reads++;
    if (reads === 1) throw new TypeError("offline");
    return new Response(null, { status: 403 });
  })("/v1/activity", {});
  await expect(poll()).rejects.toThrow("offline");
  await poll();
  expect(reads).toBe(1);
  expect(matrix.hasWorker(session)).toBe(true);
  summary.worker.attempt_id = "replacement";
  await matrix.changed(session);
  await poll();
  expect(matrix.hasWorker(session)).toBe(false);
  await poll();
  expect(reads).toBe(2);
  matrix.close();
});

test("named provider accounts show holds and sign-in without inventing quota or refreshing", async () => {
  const names = ["grok", "codex-deepseek", "deepseek-harness", "claude-deepseek", "matrix-pi-openai", "matrix-pi-deepseek"];
  const accounts = names.map(provider => ({ provider, scope: provider, machine: "work" }));
  const choice = { ...raw, settings_quota: true, accounts };
  const read = (path: string, method = "GET") =>
    dashboard(new Request("https://fixture.invalid" + path, { method }), path, choice, dataset,
      async (url, init) => {
        expect(init.method).not.toBe("POST");
        if (url.endsWith("providers"))
          return Response.json({ providers: names.map(provider => ({ ...row, primary:false, label:provider, provider })) });
        return Response.json({ usage: [] });
      });
  expect(await (await read(api))?.json()).toMatchObject({
    registry: { accounts: names.map(provider_id => ({ provider_id, id: "bound-" + provider_id })) },
  });
  expect(await (await read(api + "/usage"))?.json()).toEqual({
    accounts: names.map(provider_id => ({ provider_id, account_id: "bound-" + provider_id,
      machine_id: "work", refreshing: false, signed_in: true,
      message: provider_id === "grok" ? "On hold · Usage limit"
        : "On hold · Usage limit · Set a spending limit with your provider before using this key." })),
  });
  expect((await read("/api/usage", "POST"))?.status).toBe(409);
});

test("key accounts use confirmed key status, never a subscription or the key itself", async () => {
  const accounts = ["matrix-pi-openai","codex-deepseek","deepseek-harness","matrix-pi-deepseek","grok"]
    .map(provider => ({provider,scope:provider,machine:"work"}));
  const rows = accounts.map(({provider}, i) => ({...row,provider,label:provider,
    primary:false,holds:[],generation:i===1?0:3,signed_in:i!==1,uncertain:i===2}));
  const result = await dashboard(new Request("https://fixture.invalid"+api),api,
    {...raw,accounts},dataset,async()=>Response.json({providers:rows}));
  expect(await result?.json()).toMatchObject({
    portable_providers:["matrix-pi-openai","codex-deepseek","deepseek-harness","matrix-pi-deepseek"],
    portable_credentials:[
      {account_id:"bound-matrix-pi-openai",auth_generation:3,authentication_state:"ready",distribution_state:"current"},
      {account_id:"bound-deepseek-harness",authentication_state:"unknown",distribution_state:"unknown"},
      {account_id:"bound-matrix-pi-deepseek",auth_generation:3,authentication_state:"ready",distribution_state:"current"},
    ],
  });
});

test("Status Bar choices match named quota accounts, not additional placements", async () => {
  const path = "/api/preferences/about";
  const get = async (layout: boolean) : Promise<unknown> => (await dashboard(new Request("https://example.test" + path),
    path, {
      ...raw, settings_layout: layout, settings_quota: true, settings_limits: true,
      display_names: { accounts: { google: "Research" } },
      accounts: [...raw.accounts,
        { scope: "google", provider: "antigravity", machine: "work" },
        { scope: "other", account: "personal", provider: "codex", machine: "away" }],
    }, dataset, async () => Response.json({preferences:{scope:"about",revision:0,values:{}}})))?.json();
  expect(fieldAt(await get(true), "choices", "usage_order")).toEqual([
    {id:"bound-personal", name:"personal", identity_id:"bound-personal"},
    {id:"bound-google", name:"Research", identity_id:"bound-google"},
  ]);
  expect(objects(fieldAt(await get(false), "choices", "usage_order")).some(item => item["identity_id"] !== undefined)).toBe(false);
});

test("the resets left stand beside the quota of their account, without a timer", async () => {
  const left = { availableCount: 2, nearestCreditId: "c-1", credits: [{ id: "c-1", status: "available" }] };
  const read = async (offer: object, why: string | null) => {
    const called: string[] = [];
    const call = async (path: string) => {
      called.push(path);
      if (path === "/v1/settings/providers") return Response.json({ providers: [row] });
      if (path === "/v1/settings/usage") return Response.json({ usage: [{ label: "personal",
        quota: { read_ms: 1000, week: { used: 99, reset: 1900000000 } } }] });
      if (path === "/v1/settings/resets") return Response.json({ accounts: { personal: { left, why } } });
      throw Error(path);
    };
    const path = api + "/usage";
    const reply = await dashboard(new Request("https://example.test" + path), path,
      { ...raw, settings_quota: true, ...offer }, dataset, call);
    return { called, account: objects(fieldAt(await reply?.json(), "accounts"))[0] };
  };
  const on = await read({ settings_reset: true }, null);
  expect(on.account).toMatchObject({ resets_supported: true, reset_scheduling: false,
    usage: { provider: "openai", rate_limits: { rateLimits: { secondary: { usedPercent: 99 } }, rateLimitResetCredits: left } } });
  const off = await read({ settings_reset: true }, "account_reset_unsupported");
  expect(off.account).toMatchObject({ resets_supported: false,
    reset_unavailable_message: "This account cannot use its resets here." });
  const old = await read({}, null);
  expect(old.called).not.toContain("/v1/settings/resets");
  expect(JSON.stringify(old.account)).not.toContain("reset_scheduling");
});

test("card actions match the displayed release and pending sign-in", async () => {
  const release = [{ id: "71", reason: "usage_limit", releasable: true }];
  for (const [pending, uncertain, clear] of [[true,false,false],[false,true,false],[false,false,true]] as const) {
    const result = await dashboard(new Request("https://example.test" + api), api, raw, dataset,
      async () => Response.json({ providers: [{ ...row, pending, uncertain, release }] }));
    expect(await result?.json()).toMatchObject({
      account_controls: { accounts: [{ actions: { clear, block: false, pending } }] },
    });
  }
});
