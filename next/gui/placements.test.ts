import { Creation } from "./create.ts";
import { test, expect } from "bun:test";
import { accounts as accounts_ } from "./accounts.ts";
import { accountName } from "./names.ts";
import { agents, choices, duplicateOptions, machines, options, placeIn, placement, wanted } from "./placements.ts";
const placements = (raw: unknown) => ["codex", "antigravity", "deepseek-harness", "matrix-pi-openai", "matrix-pi-deepseek", "claude-code"].flatMap((p) => choices(raw, p));
const projects = [
  { name: "alpha", machine: "one" },
  { name: "beta", machine: "two" },
  { name: "third", machine: "one" },
];
const accounts = [
  { provider: "codex", machine: "one", scope: "first" },
  { provider: "antigravity", machine: "two", scope: "second" },
  { provider: "claude", machine: "one", scope: "closed" },
  { provider: "codex", machine: "absent", scope: "unused" },
];
test("cold choices contain only service accounts on the project's Machine", () => {
  expect(placements({ projects, accounts })).toEqual([
    { provider: "codex", machine: "one", account: "first", project: "alpha" },
    { provider: "codex", machine: "one", account: "first", project: "third" },
    { provider: "antigravity", machine: "two", account: "second", project: "beta" },
  ]);
  expect(placements({ projects, accounts: accounts.slice(1) }).map((x) => x.provider)).toEqual([
    "antigravity",
  ]);
});
test("a protected account appears only when the service offers it", () => {
  const offered = [...accounts, { provider: "claude-code", machine: "one", scope: "moved" }];
  expect(placements({ projects, accounts: offered }).filter((x) => x.account === "moved")).toEqual([
    { provider: "claude-code", machine: "one", account: "moved", project: "alpha" },
    { provider: "claude-code", machine: "one", account: "moved", project: "third" },
  ]);
  expect(placements({ projects, accounts }).some((x) => x.provider === "claude-code")).toBe(false);
});

test("the models of an account come from the service", () => {
  const efforts = [{ value: "low", name: "Low" }];
  const models = [
    { value: "one", name: "One", efforts, default: "low" },
    { value: "two", name: "Two", efforts: [] },
  ];
  const list = (given: unknown) =>
    placements({ projects, accounts: [{ ...accounts[1], models: given }] })[0]?.models;
  expect(list(models)).toEqual(models);
  for (const bad of [undefined, null, [], [{ value: 1, name: "One" }]])
    expect(list(bad)).toBeUndefined();
});
test("missing, ambiguous and malformed placement lists offer no default", () => {
  for (const bad of [
    null,
    {},
    { projects: [], accounts },
    { projects, accounts: [] },
    { projects, accounts: [...accounts, accounts[0]] },
    { projects: [...projects, projects[0]], accounts },
    { projects, accounts: [{ provider: "codex", machine: "one", scope: "../bad" }] },
  ])
    expect(placements(bad)).toEqual([]);
});

test("a project moved after the dialog opened never gets reassigned at submission", async () => {
  const calls: string[] = [];
  const creation = new Creation({
    read: () => null,
    write: () => undefined,
    side: () => "new",
    old: async () => {
      calls.push("old");
      return new Response();
    },
    call: async (path) => {
      calls.push(path);
      return Response.json({ projects: [{ name: "alpha", machine: "two" }], accounts });
    },
  });
  const response = await creation.handle(
    new Request("https://fixture.invalid/api/sessions", {
      method: "POST",
      headers: { "idempotency-key": "operation" },
      body: JSON.stringify({
        provider: "codex",
        provider_account_id: "first",
        project: "alpha",
        machine_id: "one",
      }),
    }),
  );
  expect(response.headers.get("matrix-creation-final")).toBe("1");
  expect(response.ok).toBe(false);
  expect(calls).toEqual(["/v1/projects"]);
});

const offer = { projects, accounts, session_options: true };
const asked = (change: object = {}) => ({
  agent_id: "service:codex:first",
  agent_revision: 1,
  cwd: "alpha",
  machine_id: "one",
  ...change,
});
test("the form sees one agent for each account that has a project", () => {
  expect(agents(offer).map((a) => [a["id"], a["name"], a["account_label"]])).toEqual([
    ["service:codex:first", "Codex", "first"],
    ["service:antigravity:second", "Antigravity", "second"],
  ]);
  expect(agents({ projects, accounts: [...accounts, accounts[0]] })).toEqual([]);
  expect(machines(offer).map((m) => [m["id"], m["workspaces"]])).toEqual([
    ["one", ["alpha", "third"].map((n) => ({ id: n, display_name: n, canonical_path: n }))],
    ["two", [{ id: "beta", display_name: "beta", canonical_path: "beta" }]],
    ["absent", []],
  ]);
});
test("an agent is placed only on the Machine of its account", () => {
  expect(placement(offer, JSON.stringify(asked()))).toMatchObject({
    ready: true,
    machine_id: "one",
    runtime_machine_id: "one",
    cwd: "alpha",
  });
  for (const change of [
    { cwd: "beta", machine_id: "two" },
    { cwd: "beta" },
    { agent_revision: 2 },
    { agent_id: "service:codex:unknown" },
    { agent_id: "other" },
  ])
    expect(placement(offer, JSON.stringify(asked(change)))["ready"]).toBe(false);
});
test("the choices are what the workers named, and none without the offer", () => {
  const told = [
    {
      provider: "codex",
      options: [
        {
          id: "model",
          currentValue: "a",
          options: [{ value: "a" }, { options: [{ value: "b" }] }],
        },
        { id: "reasoning_effort", currentValue: "low", options: [{ value: "low" }] },
      ],
    },
    { provider: "codex", options: undefined },
  ];
  const rows = (raw: unknown) => JSON.stringify(options(raw, told));
  expect(rows(offer)).toContain(
    '"choices":[{"model":"a","effort":null},{"model":"b","effort":null},{"model":"a","effort":"low"}]',
  );
  expect(rows({ projects, accounts })).not.toContain('"model"');
});
test("the request of the form names exactly what the person chose", () => {
  expect(
    wanted({
      ...asked({ overrides: { model: "a" } }),
      mode: "read-only",
      context_sources: [],
      runtime_machine_id: "one",
      origin: "web",
    }),
  ).toEqual({
    provider: "codex",
    provider_account_id: "first",
    project: "alpha",
    machine_id: "one",
    model: "a",
    mode: "read-only",
    context_sources: [],
  });
  const old = { agent_id: "theirs", agent_revision: 3 };
  expect(wanted(old)).toBe(old);
});
test("without an old side an unknown operation was never sent", async () => {
  const creation = new Creation({
    alone: true,
    read: () => null,
    write: () => undefined,
    side: () => "new",
    old: async () => new Response(null, { status: 410 }),
    call: async () => {
      throw new Error("sent");
    },
  });
  const reply = await creation.handle(
    new Request("https://fixture.invalid/api/sessions", {
      method: "POST",
      headers: {
        "idempotency-key": "operation",
        "matrix-receipt-only": "1",
        "matrix-creation-receipt": "1",
      },
      body: "",
    }),
  );
  expect(reply.headers.has("matrix-creation-final")).toBe(true);
});
test("unconfirmed accounts remain available only to account settings", () => {
  const item = { provider: "deepseek-harness", machine: "two", scope: "new" };
  expect(placements({ projects, accounts: [{ ...item, ready: false }] })).toEqual([]);
  expect(placements({ projects, accounts: [{ ...item, ready: true }] })).toHaveLength(1);
});

test.each(["matrix-pi-openai", "matrix-pi-deepseek"])("%s requires a named placement on the selected Machine", (provider) => {
  expect(placements({ projects, accounts: [{ provider, scope: "paid", machine: "two", ready: true }] })).toEqual([
    { provider, machine: "two", account: "paid", project: "beta" },
  ]);
  expect(placements({ projects, accounts: [{ provider, scope: "paid", machine: "two" }] })).toEqual([]);
  expect(placements({ projects, accounts: [{ provider, scope: "", machine: "two" }] })).toEqual([]);
});

test("the original fork picker compares the same public account id as the session", () => {
  expect(agents({ ...offer, session_login:true })[0]).toMatchObject({
    id:"service:codex:first", account_id:"bound-first", account_label:"first",
  });
  expect(agents(offer)[0]).toMatchObject({ account_id:"first" });
});


test("a copy previews only the chosen account's supported settings", () => {
  const raw = { ...offer, session_options:true, fork_target:true, accounts: [
    { ...accounts[0], models:[{value:"small",name:"Small",efforts:[{value:"low",name:"Low"}],default:"low"}] },
  ] };
  const source = { provider:"codex", project:"alpha", options:[{ id:"model", currentValue:"small" }] };
  const request = { provider:"codex", provider_account_id:"first", machine_id:"one" };
  expect(duplicateOptions(raw, request, source)).toMatchObject({options:[
    {id:"model", currentValue:"small"}, {id:"effort", currentValue:"low"},
  ]});
  for (const change of [{ machine_id:"two" }, { runtime_machine_id:"two" }, { provider_account_id:"missing" },
    { preset:"unknown" }, { cwd:"beta" }])
    expect(duplicateOptions(raw, { ...request, ...change }, source)).toBeUndefined();
  expect(duplicateOptions({ ...raw, fork_target:false }, request, source)).toBeUndefined();
});

test("an account with one sign-in is one agent, on each of its Machines", () => {
  const shared = {
    projects,
    accounts: [
      { provider: "codex", machine: "one", scope: "first" },
      { provider: "codex", machine: "two", scope: "first-two", account: "first", ready: true },
    ],
    display_names: { accounts: { first: "Codex" } },
    fork_target: true,
  };
  const list = agents(shared);
  expect(list.map((a) => a["id"])).toEqual(["service:codex:first"]);
  expect(accounts_(shared).map((a) => a.scope)).toEqual(["first"]);
  expect(accountName(shared, "first-two")).toBe("Codex");
  for (const [machine, project, scope] of [["one", "alpha", "first"], ["two", "beta", "first-two"]] as const) {
    const asked = { agent_id: "service:codex:first", agent_revision: 1, machine_id: machine, cwd: project };
    expect(placement(shared, JSON.stringify(asked))).toMatchObject({ ready: true, machine_id: machine });
    expect(choices(shared, "codex").find((c) => c.project === project)?.account).toBe(scope);
    expect(placeIn(shared, "first", project)).toBe(scope);
    expect(duplicateOptions(shared, { provider: "codex", provider_account_id: "first", cwd: project },
      { provider: "codex" })).toEqual({ options: [] });
  }
  expect(placement(shared, JSON.stringify({ agent_id: "service:codex:first", agent_revision: 1,
    machine_id: "one", cwd: "beta" }))["ready"]).toBe(false);
  // Until the second Machine has the credential, the account is only on the first.
  const waiting = { ...shared, accounts: shared.accounts.map((a) => ({ ...a, ready: a.machine === "one" })) };
  expect(choices(waiting, "codex").map((c) => c.machine)).toEqual(["one", "one"]);
});

test("a session on a further Machine is created in the scope of that Machine", async () => {
  const offer = { projects, accounts: [
    { provider: "codex", machine: "one", scope: "first" },
    { provider: "codex", machine: "two", scope: "first-two", account: "first" },
  ] };
  const sent: string[] = [];
  const kept = new Map<string, string>();
  const creation = new Creation({
    read: (key) => kept.get(key) ?? null,
    write: (key, value) => void kept.set(key, value),
    side: () => "new",
    old: async () => new Response(),
    call: async (path) => {
      sent.push(path);
      return path === "/v1/projects" ? Response.json(offer) : new Response(null, { status: 503 });
    },
  });
  await creation.handle(new Request("https://fixture.invalid/api/sessions", {
    method: "POST",
    headers: { "idempotency-key": "operation" },
    body: JSON.stringify({ agent_id: "service:codex:first", agent_revision: 1, machine_id: "two", cwd: "beta" }),
  }));
  expect(sent).toContain("/accounts/first-two/v1/commands");
});

test("Create offers the isolated gateway only on its confirmed Machine", () => {
  const provider = "claude-deepseek";
  const item = { provider, machine: "two", scope: "isolated" };
  expect(choices({ projects, accounts: [item] }, provider)).toEqual([]);
  expect(choices({ projects, accounts: [{ ...item, ready: false }] }, provider)).toEqual([]);
  const raw = {projects, accounts: [{...item,ready:true}]};
  expect(choices(raw, provider)).toEqual([
    { provider, machine: "two", account: "isolated", project: "beta" },
  ]);
  expect(choices(raw, "claude-code")).toEqual([]);
});

test("a sleeping Machine does not disable the other Machine or move its projects", () => {
  for (const connected of [true, false, true]) {
    const snapshot = {
      projects,
      accounts: accounts.slice(0, 2),
      settings_machines: true,
      machine_rows: [
        { machine: "one", connected: true, used: 0, maximum: 2, since_ms: 10, version: "2.1" },
        { machine: "two", connected, used: 1, maximum: 2, since_ms: 20, version: "2.1" },
      ],
    };
    expect(machines(snapshot)).toMatchObject([
      { id: "one", schedulable: true, status: "online" },
      { id: "two", schedulable: connected, status: connected ? "online" : "offline" },
    ]);
    expect(choices(snapshot, "codex").map((entry) => entry.project)).toEqual(["alpha", "third"]);
  }
});

test("an account whose Machine holds no project serves the projects of its hands, where they have none", async () => {
  const head = { provider: "antigravity", machine: "head", scope: "far", hands: ["one", "two"] };
  const raw = { projects, accounts: [head, ...accounts] };
  const far = (project: string, machine: string) =>
    ({ provider: "antigravity", machine, runtime: "head", account: "far", project });
  // Machine two has its own account; the head stays unused there.
  expect(choices(raw, "antigravity")).toEqual([
    far("alpha", "one"),
    far("third", "one"),
    { provider: "antigravity", machine: "two", account: "second", project: "beta" },
  ]);
  // Until that account is signed out.
  const out = accounts.map((a) => (a.scope === "second" ? { ...a, ready: false } : a));
  expect(choices({ projects, accounts: [head, ...out] }, "antigravity")).toContainEqual(far("beta", "two"));
  const ask = (cwd: string, machine_id: string) => placement(raw, JSON.stringify({
    agent_id: "service:antigravity:far", agent_revision: 1, cwd, machine_id }));
  expect(ask("alpha", "one")).toMatchObject({ ready: true, machine_id: "one", runtime_machine_id: "head" });
  // The head is no place for a project.
  expect(ask("alpha", "head")).toMatchObject({ ready: false });
  expect(machines(raw).find((m) => m["id"] === "head")).toMatchObject({ workspaces: [] });
  expect(placeIn(raw, "far", "alpha")).toBe("far");
  const body = { provider: "antigravity", provider_account_id: accounts_(raw).find((a) => a.scope === "far")?.scope, cwd: "alpha" };
  expect(duplicateOptions({ ...raw, fork_target: true }, body, { provider: "codex" })).toBeUndefined();
  for (const hands of [null, "one", ["../bad"]])
    expect(choices({ projects, accounts: [{ ...head, hands }] }, "antigravity")).toEqual([]);

  const sent: unknown[] = [];
  const creation = new Creation({
    read: () => null,
    write: () => undefined,
    side: () => "new",
    old: async () => new Response(),
    call: async (path, init) => {
      if (typeof init?.body === "string") sent.push([path, JSON.parse(init.body)]);
      return Response.json(raw);
    },
  });
  await creation.handle(new Request("https://fixture.invalid/api/sessions", {
    method: "POST",
    headers: { "idempotency-key": "operation" },
    body: JSON.stringify({ provider: "antigravity", provider_account_id: "far", project: "alpha", machine_id: "one" }),
  }));
  expect(JSON.stringify(sent)).toContain('"project":"alpha"');
  expect(JSON.stringify(sent)).toContain("far");
});

test("one Google sign-in for every Machine keeps the work beside its files and has the head only as a reserve", () => {
  const google = { provider: "antigravity", account: "google" };
  const shared = [
    { provider: "antigravity", machine: "one", scope: "google" },
    { ...google, machine: "two", scope: "google-two" },
    { ...google, machine: "head", scope: "google-head", hands: ["one", "two"] },
  ];
  const at = (accounts: readonly unknown[]) =>
    choices({ projects, accounts }, "antigravity").map((c) => [c.project, c.runtime ?? c.machine]);
  expect(at(shared)).toEqual([["alpha", "one"], ["third", "one"], ["beta", "two"]]);
  // One account for the person, wherever it runs.
  expect(agents({ projects, accounts: shared })).toHaveLength(1);
  const out = shared.map((a) => (a.scope === "google-two" ? { ...a, ready: false } : a));
  expect(at(out)).toEqual([["alpha", "one"], ["third", "one"], ["beta", "head"]]);
  const ask = (accounts: readonly unknown[]) => placement({ projects, accounts }, JSON.stringify({
    agent_id: "service:antigravity:google", agent_revision: 1, cwd: "beta", machine_id: "two" }));
  expect(ask(shared)).toMatchObject({ ready: true, runtime_machine_id: "two" });
  expect(ask(out)).toMatchObject({ ready: true, machine_id: "two", runtime_machine_id: "head" });
  expect(placeIn({ projects, accounts: shared }, "google", "beta")).toBe("google-two");
  expect(placeIn({ projects, accounts: out }, "google", "beta")).toBe("google-head");
});
