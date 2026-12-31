import { readObject } from "./fixture/inspect.ts";
import { expect, test } from "bun:test";
import { copyId, fork, notForkable } from "./fork.ts";
import { Matrix } from "./line.ts";
import { offered } from "./manage.ts";
import { inspect } from "./paths.ts";
import { machines } from "./placements.ts";
import { Service } from "./service.ts";
import type { Json } from "./wire.ts";

const row = (session: string, more: Json = {}): Json => ({
  session,
  provider: "codex",
  project: "demo",
  title: "Work",
  created_ms: 1,
  changed_ms: 2,
  last: 9,
  activity: "idle",
  approvals: 0,
  questions: 0,
  queued: 0,
  start: { tag: "ready" },
  ...more,
});
const answer = (position: number, text: string): Json => ({
  position,
  prompt: "p",
  frame: JSON.stringify({
    type: "runtime",
    frame: {
      type: "worker_event",
      session_id: "n-b",
      worker_epoch: "w",
      runtime_seq: position,
      event: {
        event: "update",
        update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text } },
      },
    },
  }),
});
const accepted = (asked: Json): Response =>
  Response.json({ tag: "accepted", session: asked["session"], operation: asked["operation"] });
const cut = (): Response => new Response("", { status: 502 });

function service(rows: readonly Json[], replies: ((asked: Json) => Response)[] = []) {
  const asked: Json[] = [];
  const ranges: Json[] = [];
  const it = new Service((path, init) => {
    const body: Json = readObject(init.body);
    if (path === "/v1/transcript") {
      ranges.push(body);
      return Promise.resolve(Response.json({ events: [answer(1, "one")], first: 1, last: 1 }));
    }
    if (body["tag"] === "list")
      return Promise.resolve(Response.json({ tag: "listing", sessions: rows }));
    if (body["tag"] === "history")
      return Promise.resolve(
        Response.json({ tag: "record", summary: row(String(body["session"])), items: [] }),
      );
    asked.push(body);
    return Promise.resolve(replies.shift()?.(body) ?? cut());
  });
  return { it, asked, ranges };
}

test("a lost fork reply is checked by operation and session without replay", async () => {
  const { it, asked } = service([], [cut, (q) => Response.json({
    tag: "lookup_result", operation: q["operation"],
    record: { tag: "record", summary: row(String(q["session"])), items: [] },
  })]);
  const session = await copyId("n-a", "duplicate-1");
  expect(session).toMatch(/^n-[\da-f]{32}$/);
  const body = { operation: "duplicate-1", message_id: "m-1", config: {} };
  expect(await fork(it, "n-a", body)).toEqual({ state: "done", session });
  expect(asked).toEqual([
    { tag: "fork", operation: "duplicate-1", session, source: "n-a", message: "m-1" },
    { tag: "lookup", operation: "duplicate-1", session },
  ]);
  const silent = service([], [cut, cut, accepted]);
  expect((await fork(silent.it, "n-a", body)).state).toBe("unclear");
  expect(silent.asked).toHaveLength(2);
  const other = service([], [(one) => accepted({ ...one, session: "n-other" })]);
  expect((await fork(other.it, "n-a", body)).state).toBe("unclear");
});

test("a fork that would change something is not sent", async () => {
  const { it, asked } = service([], [accepted]);
  for (const more of [
    { config: { mode: "full" } },
    { agent_id: "service:codex:other:extra" },
    { latest_completed: true },
    { operation: 1 },
  ])
    expect((await fork(it, "n-a", { operation: "one", ...more })).state).toBe("refused");
  expect(asked).toEqual([]);
});

test("the page is told what can be forked and where a session comes from", async () => {
  const rows = [
    row("n-c", { forked: { session: "n-b", before: 4 }, title: "Work (fork)" }),
    row("n-b", { forked: { session: "n-a", before: 7 }, trashed_ms: 5 }),
    row("n-a"),
    row("n-g", { provider: "antigravity" }),
  ];
  const { it, ranges } = service(rows);
  const line = new Matrix(it);
  let shown: unknown;
  await line.connect((message) => {
    if (message["type"] === "sessions") shown = message["sessions"];
  }, { fork: true });
  expect(shown).toMatchObject([
    { id: "n-c", forked_from: "n-b", workspace_id: "demo" },
    { id: "n-b", forked_from: "n-a" },
    { id: "n-a" },
    { id: "n-g", next_fork: "Only Codex sessions can be forked in the new Matrix" },
  ]);
  expect(await line.lineage("n-c")).toMatchObject({
    session_id: "n-c",
    hops: [
      { depth: 1, session_id: "n-b", child_session_id: "n-c", before_seq: 4, parent_state: "trashed" },
      { depth: 2, session_id: "n-a", child_session_id: "n-b", before_seq: 7, parent_state: "live" },
    ],
  });
  expect(await line.lineage("n-a")).toMatchObject({ hops: [] });
  // Never more of the source than the copy has, and only of its own source.
  await line.inherited("n-c", "n-b", 99);
  expect(ranges.at(-1)).toMatchObject({ session: "n-b", before: 4 });
  expect(await line.inherited("n-c", "n-g", 3)).toBeUndefined();
});

test("forking follows its offer and only the paths of a new session", async () => {
  expect(offered({ fork: true })).toMatchObject({ fork: true });
  expect(offered({ fork: true }, false)).toMatchObject({ fork: false });
  const raw = { accounts: [{ provider: "codex", scope: "a", machine: "one" }], projects: [] };
  expect(machines(raw)[0]).not.toHaveProperty("capabilities");
  expect(machines({ ...raw, fork: true })[0]).toMatchObject({ capabilities: { native_fork: true } });
  const ask = (path: string, method = "GET") =>
    inspect(new Request("https://matrix.test/api/sessions/" + path, { method }));
  expect(await ask("n-a/fork", "POST")).toBe("new");
  expect(await ask("n-a/fork")).toBe("refused");
  expect(await ask("n-a/duplicate", "POST")).toBe("new");
  expect(await ask("n-a/duplicate/options", "POST")).toBe("new");
  expect(await ask("n-a/duplicate/options")).toBe("refused");
  expect(await ask("n-a/lineage")).toBe("new");
  expect(await ask("n-a/lineage/n-b/history?before_seq=4&edge_version=1&v=0")).toBe("new");
  expect(await ask("n-a/lineage/n-b/history?before_seq=x")).toBe("refused");
  expect(await ask("sess-a/lineage")).toBe("old");
});

test("lineage names children before siblings and excludes unrelated sessions", async () => {
  const copied = (id: string, session: string) => row(id, { forked: { session, before: 2 } });
  const { it } = service([
    row("n-a"), copied("n-b", "n-a"), { ...copied("n-c", "n-a"), trashed_ms: 7 },
    copied("n-d", "n-b"), row("n-other"),
  ]);
  const line = new Matrix(it);
  await line.connect(() => {});
  expect((await line.lineage("n-b"))["branches"]).toEqual([]);
  await line.connect(() => {}, { conversation_branches: true });
  expect((await line.lineage("n-b"))["branches"]).toMatchObject([
    { session_id: "n-d", relation: "child", trashed: false },
    { session_id: "n-c", relation: "sibling", trashed: true },
  ]);
});

test("a fork names its exact agent and settings, a duplicate requests linked context",async()=>{
  const {it,asked}=service([], [accepted,accepted]);
  const body={operation:"one", agent_id:"service:codex:fixture",overrides:{model:"large",effort:"low"}};
  expect((await fork(it,"n-a",body)).state).toBe("done");
  expect(asked[0]?.["target"]).toEqual({provider:"codex",account:"fixture",model:"large",effort:"low"});
  expect((await fork(it,"n-a",{...body,operation:"two",project:"demo",inherit_settings:false,before_seq:19},true)).state).toBe("done");
  expect(asked[1]?.["target"]).toMatchObject({linked:true,project:"demo",inherit:false,before:19});
  expect((await fork(it,"n-a",{...body,include_uncommitted:true},true)).state).toBe("refused");
  expect(asked).toHaveLength(2);
});

test("only a native copy of the pinned agent inherits its saved revision", async () => {
  const agent = { id: "agt_0123456789", revision: 3 };
  const { it, asked } = service([row("n-a", { agent, fork_account: "a" })], [accepted]);
  const line = new Matrix(it);
  let shown: unknown;
  await line.connect((message) => {
    if (message["type"] === "sessions") shown = message["sessions"];
  }, { fork: true });
  expect(shown).toMatchObject([{ id: "n-a", agent_id: agent.id, agent_revision: 3 }]);
  const body = { operation: "copy-1", agent_id: agent.id };
  expect((await line.fork("n-a", { ...body, agent_id: "agt_012345678a" })).state).toBe("refused");
  expect((await line.fork("n-a", body, true)).state).toBe("refused");
  expect((await line.fork("n-a", { ...body, provider: "codex" })).state).toBe("refused");
  expect((await line.fork("n-a", body)).state).toBe("done");
  expect(asked).toHaveLength(1);
  expect(asked[0]).not.toHaveProperty("target");
});

test("a managed call cannot be forked even when it has a worktree", () => {
  const source = { provider: "codex", project: "demo" } as const;
  const reason = <T extends Parameters<typeof notForkable>[0]>(r:T) => notForkable(r);
  expect(reason(source)).toBeUndefined();
  expect(reason({ ...source, parent: "n-source" })).toBeUndefined();
  expect(reason({ ...source, parent: "n-source", call: { id: "c-one" } })).toBe("A managed call cannot be forked");
});

test("the page can link a copy to a saved agent on the source project", async () => {
  const profile = {
    id: "agt_0123456789", revision: 3, name: "Editor", runtime: "codex", backend: "codex",
    account_id: "a", model: "chosen", effort: "medium", archived: false, allow_session_override: false,
  };
  const offer = {
    fork: true, fork_target: true, settings_agents: true, session_login: true,
    agent_profiles: [profile], projects: [{ name: "demo", machine: "two" }],
    accounts: [
      { provider: "codex", scope: "a", machine: "one" },
      { provider: "codex", scope: "a-two", account: "a", machine: "two" },
    ],
  };
  const { it, asked } = service([row("n-a")], [accepted]);
  const line = new Matrix(it);
  await line.connect(() => {}, offer);
  const body = { operation: "copy-1", agent_id: profile.id, before_seq: 19 };
  for (const extra of [{ config: { model: "other" } }, { agent_revision: 2 },
    { overrides: { effort: "high" } }, { provider_account_id: "other" }, { project: "other" },
    { agent_id: "agt_012345678a" }, { include_uncommitted: true }]) {
    expect((await line.fork("n-a", { ...body, ...extra }, true)).state).toBe("refused");
  }
  expect(asked).toHaveLength(0);
  expect((await line.fork("n-a", body, true)).state).toBe("done");
  expect(asked[0]?.["target"]).toEqual({
    provider: "codex", account: "a-two", project: "demo", linked: true, before: 19,
    agent: { id: profile.id, revision: 3 }, model: "chosen", effort: "medium",
  });
});
