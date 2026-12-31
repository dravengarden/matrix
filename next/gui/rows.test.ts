import { readObject } from "./fixture/inspect.ts";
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
// A list row is a detail row without the facts which only a detail read tells.
async function line(sessions: Json[] = [parent, free, child], detail: () => Json = () => child) {
  const it = new Matrix(
    new Service((path, init) => {
      if (path === "/v1/transcript")
        return Promise.resolve(Response.json({ events: [], first: 0, last: 0 }));
      const asked: unknown = readObject(init.body);
      return Promise.resolve(
        Response.json(
          record(asked) && asked["tag"] === "list"
            ? { tag: "listing", sessions }
            : { tag: "record", summary: detail(), items: [] },
        ),
      );
    }),
  );
  const sent: Json[] = [];
  await it.connect((message) => sent.push(message), offer);
  const rows = sent.find((message) => message["type"] === "sessions")?.["sessions"];
  return { it, sent, rows: array(rows) ? rows.filter(record) : [] };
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

test("a row tells the name of its Machine beside the ID", async () => {
  const { it, sent } = await line();
  const named = { ...offer, display_names: { machines: { "m-one": "studio.one" } } };
  await it.connect((message) => sent.push(message), named);
  const rows = sent.findLast((message) => message["type"] === "sessions")?.["sessions"];
  expect(rows).toMatchObject([
    { id: "n-parent", machine_id: "m-one", machine_name: "studio.one" },
    { id: "n-free", machine_id: "m-two" },
    { id: "n-child", machine_id: "m-two" },
  ]);
  expect(array(rows) && record(rows[1]) && "machine_name" in rows[1]).toBe(false);
  const all = { ...named, display_names: { machines: { "m-two": "office" } } };
  await it.connect((message) => sent.push(message), all);
  const calls: unknown = await (await it.calls({ session: "n-parent" })).json();
  expect(calls).toMatchObject({
    calls: [{ runtime_machine_id: "m-two", placement: { machine_id: "m-two" }, machine_name: "office" }],
  });
});

test("an ended worker rests without a wait until a message needs it", async () => {
  const again = { ...parent, again: "offered" };
  const ended = { attempt_id: "a", state: "ended" };
  const { rows } = await line([
    again,
    { ...again, session: "n-ended", worker: ended },
    { ...again, session: "n-queue", queued: 1, worker: ended },
    { ...again, session: "n-dead", worker: { attempt_id: "a", state: "available" } },
    { ...again, session: "n-held", holds: ["suspended"] },
  ]);
  const wait = { resource_wait: "The agent stopped", resource_wait_action: "reload" };
  expect(rows[0]).toMatchObject({ status: "exited" });
  expect(rows[1]).toMatchObject({ status: "exited" });
  for (const row of rows.slice(0, 2)) {
    expect(row).not.toHaveProperty("resource_wait");
    expect(row).not.toHaveProperty("resource_wait_action");
  }
  expect(rows[2]).toMatchObject({ status: "exited", ...wait });
  expect(rows[3]).toMatchObject({ status: "running", ...wait });
  expect(rows[4]?.["resource_wait"]).toMatch(/hold/);
});

test("a dead worker found by the first list asks for Resume, also after a refresh", async () => {
  const again = { ...parent, again: "offered" };
  const dead = { ...again, worker: { attempt_id: "a", state: "available" } };
  const sessions: Json[] = [dead];
  const { it, sent, rows } = await line(sessions, () => dead);
  const wait = { status: "running", resource_wait_action: "reload" };
  expect(rows[0]).toMatchObject(wait);
  await it.changed("n-parent");
  expect(sent.findLast((m) => m["type"] === "session_updated")?.["session"]).toMatchObject(wait);
  // The worker is gone when the list offers Resume and names none.
  sessions[0] = again;
  await it.refresh(new AbortController().signal);
  const last = sent.findLast((m) => m["type"] === "sessions")?.["sessions"];
  expect(last).toMatchObject([{ status: "exited" }]);
  expect(array(last) && record(last[0]) && "resource_wait_action" in last[0]).toBe(false);
});

test("the list tells the model of a session nobody has opened", async () => {
  const options = [{ id: "model", currentValue: "gpt-test" }];
  const { sent } = await line([parent, { ...free, options }]);
  expect(sent.filter((message) => message["type"] === "config_options")).toEqual([
    { type: "config_options", session_id: "n-free", options },
  ]);
});

test("a refresh tells a changed model of a closed session once", async () => {
  const model = (now: string) => [{ id: "model", currentValue: now }];
  const sessions: Json[] = [parent, { ...free, options: model("one") }];
  const { it, sent } = await line(sessions);
  const told = () => sent.filter((m) => m["type"] === "config_options").map((m) => m["options"]);
  const refresh = () => it.refresh(new AbortController().signal);
  await refresh();
  expect(told()).toEqual([model("one")]);
  sessions[1] = { ...free, options: model("two") };
  await refresh();
  await refresh();
  expect(told()).toEqual([model("one"), model("two")]);
});

test("a deletion lookup cannot put an older busy row over newer idle history", async () => {
  const busy = {...parent, activity:"busy", order:1};
  const idle = {...parent, order:2};
  const lookup = Promise.withResolvers<void>();
  const finish = Promise.withResolvers<void>();
  let first = true;
  const it = new Matrix(new Service(async (path, init) => {
    if (path === "/v1/trash") {
      lookup.resolve();
      await finish.promise;
      return new Response(null, {status:503});
    }
    if (path === "/v1/transcript") return Response.json({events:[],first:0,last:0});
    const q = readObject(init.body);
    return Response.json(q["tag"] === "list" ? {tag:"listing",sessions:first?[busy,free]:[busy]}
      : {tag:"record",summary:idle,items:[]});
  }));
  const sent: Json[] = [];
  await it.connect(m=>sent.push(m), {...offer,delete_permanently:true});
  first = false;
  const refresh = it.refresh(new AbortController().signal);
  await lookup.promise;
  await it.bootstrap(parent.session);
  sent.length = 0;
  finish.resolve();
  await refresh;
  expect(sent.find(m=>m["type"]==="sessions")?.["sessions"]).toMatchObject([{id:parent.session,status:"running"}]);
  it.close();
});

test("a delegated session is filed under its planner without becoming a managed call", async () => {
  const { rows, it } = await line([parent, { ...free, parent: parent.session }, child]);
  expect(rows[1]).toMatchObject({ parent_session_id: parent.session, parent_relation: "delegation" });
  expect(rows[2]).toMatchObject({ parent_session_id: parent.session, parent_relation: "spawned" });
  const result: unknown = await (await it.calls({ session: parent.session })).json();
  expect(result).toMatchObject({ calls: [{ call_id: "c-one" }] });
});
