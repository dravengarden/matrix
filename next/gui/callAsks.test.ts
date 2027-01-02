import { expect, test } from "bun:test";
import { approvalInput, CallAsks, decideCalls } from "./callAsks.ts";
import { decodeSummary, Refusal } from "../crates/service/contract.generated.ts";

const row = (call_asks?: unknown) => {
  const found = decodeSummary({
    title: "", created_ms: 0, changed_ms: 0, last: 0, activity: "idle", approvals: 0, questions: 0, queued: 0,
    session: "n-a", provider: "codex", start: { tag: "ready" }, ...(call_asks === undefined ? {} : { call_asks }),
  });
  if (found instanceof Refusal) throw new Error(JSON.stringify(found));
  return found;
};

test("the page hears once of a question, and once of its end", () => {
  const asks = new CallAsks();
  expect(asks.news([row()])).toEqual([]);
  const item = { id: "apr-1", agent: "codex", purpose: "review", summary: "title=x", preset: "astra-6-3-max" };
  const open = row({ items: [item], ids: ["apr-1", "apr-2"], revision: 4, until_ms: 1500 });
  expect(asks.news([open], 1000)).toEqual([{ type: "call_approval", session_id: "n-a", approval: {
    schema: 1, caller: "codex", reason: "preset_approval_required", requests: 2, agents: ["codex"],
    items: [{ approval_request_id: "apr-1", agent: "codex", purpose: "review", summary: "title=x", preset: "astra-6-3-max" }],
    request_ids: ["apr-1", "apr-2"], prompt_revision: 4, ttl_ms: 500,
  } }]);
  expect(asks.news([open], 1100)).toEqual([]);
  expect(asks.news([row()])).toEqual([{ type: "call_approval", session_id: "n-a", approval: null }]);
});

test("an answer names what the page showed, and nothing else passes", async () => {
  const req = (body: unknown) => new Request("http://x/api/sessions/n-a/calls/approval", { method: "POST", body: JSON.stringify(body) });
  const sent: unknown[] = [];
  const reply = await decideCalls(async (path, init) => {
    sent.push(path, await new Response(init?.body).json());
    return new Response(null, { status: 409 });
  }, req({ decision: "once", presented: ["apr-1"], prompt_revision: 4 }));
  expect(reply.status).toBe(409);
  expect(sent).toEqual(["/v1/calls/approval", { session: "n-a", decision: "once", presented: ["apr-1"] }]);
  for (const body of [{ decision: "session", presented: ["apr-1"] }, { decision: "once" }, { decision: "once", presented: [] }, { decision: "once", presented: ["a"], session: "n-b" }])
    expect(await approvalInput(req(body))).toBeUndefined();
});
