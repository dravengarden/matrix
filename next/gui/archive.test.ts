import { expect, test } from "bun:test";
import { Archive } from "./off.ts";
const name = "a".repeat(64) + ".jpg";
const item = {
  seq: 3,
  ts_ms: 5,
  update: {
    sessionUpdate: "agent_message_chunk",
    content: { type: "image", url: "/api/artifacts/" + name },
  },
};
const lineage = {
  session_id: "old",
  branches: [],
  hops: [{ session_id: "parent", edge_version: 4, before_seq: 6 }],
};
async function fixture() {
  const seen: string[] = [];
  const call = async (path: string) => {
    seen.push(path);
    switch (path) {
      case "/v1/archive":
        return Response.json({
          digest: "d",
          sessions: [{ id: "first" }],
          left_out: [{ id: "out", reason: "unreadable" }],
          next: "first",
        });
      case "/v1/archive?after=first":
        return Response.json({ digest: "d", sessions: [{ id: "old" }] });
      case "/v1/archive/old/about":
        return Response.json({
          lineage,
          hops: ["parent"],
          children: [{ id: "help/1", count: 2 }],
          notes: [],
        });
      case "/v1/archive/old?child=help%2F1":
        return Response.json({ events: [item], first: 1, last: 3 });
      case "/v1/archive/old?child=help%2F1&before=3":
        return Response.json({ events: [{ ...item, seq: 1 }], first: 1, last: 3 });
      case "/v1/archive/old?hop=parent&before=6":
        return Response.json({ first: 1, last: 3, events: [{ ...item, session_id: "parent" }] });
      case "/v1/archive/attachments/" + name:
        return new Response("bytes");
      default:
        return new Response(null, { status: 404 });
    }
  };
  const notices: string[] = [];
  const archive = new Archive((m) => notices.push(m));
  await archive.load(call);
  const ask = (path: string, method = "GET") =>
    archive.read(new Request("https://fixture.invalid/api/" + path, { method }), call);
  return { archive, ask, seen, notices };
}
test("R11 follows the list cursor and explains omitted device rows", async () => {
  const { archive } = await fixture();
  expect(archive.rows([{ id: "out" }]).map((x) => x["title"])).toEqual([
    "Device copy · unreadable · out",
    "Archive · first",
    "Archive · old",
  ]);
});
test("R11 scopes fork history to the descendant and checks the edge", async () => {
  const { ask } = await fixture();
  expect(await (await ask("sessions/old/lineage")).json()).toEqual(lineage);
  const path = "sessions/old/lineage/parent/history?before_seq=6&edge_version=";
  expect((await ask(path + "1")).status).toBe(409);
  expect(await (await ask(path + "4")).json()).toMatchObject({
    session_id: "parent",
    events: [{ seq: 3 }],
    edge_version: 4,
    is_sealed: true,
    next_before_seq: 3,
    reached_start: false,
  });
});
test("R11 helper pages keep their own cursor, attachment and parent", async () => {
  const { ask } = await fixture();
  const path = "sessions/old/subagents/help%2F1/transcript";
  expect(await (await ask(path)).json()).toMatchObject({
    events: [{ seq: 3, update: { content: { url: "/api/artifacts/" + name } } }],
    more_before: true,
  });
  expect(await (await ask(path + "?before_seq=3")).json()).toMatchObject({
    events: [{ seq: 1 }],
    more_before: false,
  });
  // Live helpers re-read the last coalesced chunk, so an answer must advance beyond it.
  expect(await (await ask(path + "?after_seq=0")).json()).toMatchObject({
    events: [{ seq: 1 }, { seq: 3 }],
    more_after: false,
  });
  expect(await (await ask(path + "?after_seq=3")).json()).toMatchObject({
    events: [],
    more_after: false,
  });
});
test("R11 missing parts are explicit and only exact attachment reads pass", async () => {
  const { ask, seen, notices } = await fixture();
  expect(await (await ask("artifacts/" + name)).text()).toBe("bytes");
  for (const p of [
    "sessions/old/subagents/gone/transcript",
    "sessions/old/lineage/missing/history?before_seq=3",
    "artifacts/" + "e".repeat(64) + ".png",
  ]) {
    const result = await ask(p);
    expect(result.ok).toBe(false);
    expect(await result.text()).toContain("archive");
  }
  expect(notices.length).toBe(3);
  const before = seen.length;
  for (const p of ["artifacts/" + name + "/other", "artifacts/not-image", "sessions/n-x/lineage"])
    expect((await ask(p)).ok).toBe(false);
  expect((await ask("artifacts/" + name, "POST")).ok).toBe(false);
  expect(seen.length).toBe(before);
});
