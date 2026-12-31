import { readObject } from "./fixture/inspect.ts";
import { expect, test } from "bun:test";
import { record } from "../crates/service/contract.generated.ts";
import { Matrix } from "./line.ts";
import { Service } from "./service.ts";

test("a stale permission click cannot answer the only open question with the same option", async () => {
  const session = "n-a";
  const summary = {
    session, title: "Test", provider: "codex", created_ms: 1, changed_ms: 2,
    activity: "busy", approvals: 1, questions: 0, queued: 0, last: 0, start: { tag: "ready" },
  };
  const approval = {
    tag: "approval", epoch: 2, sequence: 3, request: "current", question: "Allow?", options: ["yes"],
  };
  const sent: unknown[] = [];
  const errors: unknown[] = [];
  const line = new Matrix(new Service(async (_, init) => {
    if (typeof init.body !== "string") throw new Error("missing request");
    const body: unknown = readObject(init.body);
    if (!record(body)) throw new Error("invalid request");
    if (body["tag"] === "list") return Response.json({ tag: "listing", sessions: [summary] });
    if (body["tag"] === "history")
      return Response.json({
        tag: "record", summary,
        items: [{ prompt: "op", text: "ask", state: { tag: "running", approval } }],
      });
    if (body["tag"] === "approve") {
      sent.push(body);
      return Response.json({ tag: "accepted", session, operation: body["operation"] });
    }
    return Response.json({ events: [], first: 0, last: 0 });
  }));
  await line.connect((message) => {
    if (message["type"] === "error") errors.push(message["message"]);
  });
  await line.bootstrap(session);
  const choose = (id: string) =>
    line.receive({ type: "permission", session_id: session, request_id: id, option_id: "yes" });
  await choose("previous");
  expect(sent).toEqual([]);
  expect(errors).toEqual(["No single open question matches this choice."]);

  await choose("current");
  expect(sent).toHaveLength(1);
  expect(sent[0]).toMatchObject({
    tag: "approve", session, request: "current", epoch: 2, sequence: 3, option: "yes",
  });
  line.close();
});
