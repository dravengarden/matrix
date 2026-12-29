import { expect, test } from "bun:test";
import { array, record } from "../crates/service/contract.generated.ts";
import { Matrix } from "./line.ts";
import { Service } from "./service.ts";
import type { Json } from "./wire.ts";

const row = {
  provider: "codex",
  start: { tag: "ready" },
  activity: "idle",
  created_ms: 1,
  changed_ms: 2,
  last: 0,
  approvals: 0,
  questions: 0,
  queued: 0,
};
const parent = { ...row, session: "n-parent", title: "Parent", project: "demo", calls: true };
const free = { ...row, session: "n-free", title: "Free", login_scope: "two" };
const child = {
  ...free,
  session: "n-child",
  title: "Child",
  parent: "n-parent",
  call: { id: "c-one", purpose: "task", state: "finished", notice: "owed" },
};
const offer = {
  accounts: [
    { machine: "m-one", provider: "codex", scope: "one" },
    { machine: "m-two", provider: "codex", scope: "two" },
  ],
  projects: [{ machine: "m-one", name: "demo" }],
};
async function line() {
  const it = new Matrix(
    new Service((path, init) => {
      if (path === "/v1/transcript")
        return Promise.resolve(Response.json({ events: [], first: 0, last: 0 }));
      const asked: unknown = JSON.parse(String(init.body));
      return Promise.resolve(
        Response.json(
          record(asked) && asked["tag"] === "list"
            ? { tag: "listing", sessions: [parent, free, child] }
            : { tag: "record", summary: child, items: [] },
        ),
      );
    }),
  );
  const sent: Json[] = [];
  await it.connect((message) => sent.push(message), offer);
  const rows = sent.find((message) => message["type"] === "sessions")?.["sessions"];
  return { it, rows: array(rows) ? rows.filter(record) : [] };
}

test("a session without a project shows the Machine of its account", async () => {
  const { rows } = await line();
  expect(rows.map((one) => [one["id"], one["machine_id"]])).toEqual([
    ["n-parent", "m-one"],
    ["n-free", "m-two"],
    ["n-child", "m-two"],
  ]);
});

test("a finished child shows its own title and no wait", async () => {
  const { rows } = await line();
  expect(rows[2]?.["title"]).toBe("Child");
  expect(rows[2]?.["resource_wait"]).toBeUndefined();
});

test("a call tells the Machine and the account of its child", async () => {
  const { it } = await line();
  const list: unknown = await (await it.calls({ session: "n-parent" })).json();
  expect(list).toMatchObject({
    calls: [
      {
        provider_account_id: "bound-two",
        runtime_machine_id: "m-two",
        placement: { machine_id: "m-two" },
      },
    ],
  });
});
