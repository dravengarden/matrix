import { Creation } from "./create.ts";
import { test, expect } from "bun:test";
import { placements } from "./placements.ts";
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
