import { matcher, readObject } from "./fixture/inspect.ts";
import { expect } from "bun:test";
import { sleep, test } from "./fixture/time.ts";
import { record } from "../crates/service/contract.generated.ts";
import { Matrix } from "./line.ts";
import { Service } from "./service.ts";
import type { Json } from "./wire.ts";

const session = "n-skill";
const expanded = 'Use Matrix MCP skill "review" to review the change';
const activate = { type: "activate_draft", session_id: session, id: "d", cmid: "send" };

function fixture(mode: "fast" | "slow" | "refused" | "unknown" | "replaced") {
  const started = Promise.withResolvers<void>();
  const release = Promise.withResolvers<void>();
  const prompts: Json[] = [];
  const replies: Json[] = [];
  const sequence: string[] = [];
  let draft = { id: "d", text: "/matrix:review the change", revision: 7 };
  const line = new Matrix(new Service(async (path, init) => {
    if (path === "/v1/transcript") return Response.json({ events: [], first: 0, last: 0 });
    const body: unknown = readObject(init.body);
    if (!record(body)) throw new Error("expected command");
    const summary = { session, title: "draft", provider: "codex", activity: "idle", approvals: 0,
      questions: 0, queued: 0, created_ms: 1, changed_ms: 1, last: 0, start: { tag: "ready" }, drafts: draft.revision };
    const page = { tag: "record", summary, items: [] };
    const operation = body["operation"];
    switch (body["tag"]) {
      case "list": return Response.json({ tag: "listing", sessions: [summary] });
      case "history": return Response.json(page);
      case "drafts": return Response.json({ tag: "drafts", session, items: prompts.length > 0 ? [] : [draft] });
      case "save_draft":
        started.resolve();
        if (mode === "slow") await release.promise;
        if (mode === "refused") return Response.json({ tag: "not_accepted", reason: "changed" }, { status: 409 });
        if (mode === "unknown") return new Response("", { status: 502 });
        sequence.push("saved");
        draft = { id: "d", revision: 8, text: String(body["text"]) };
        if (mode === "replaced") draft = { id: "d", revision: 9, text: "another edit" };
        return Response.json({ tag: "stored", operation, session });
      case "prompt":
        sequence.push("prompt");
        prompts.push(body);
        if (!record(body["draft"]) || body["draft"]["revision"] !== draft.revision)
          return Response.json({ tag: "not_accepted", reason: "changed" }, { status: 409 });
        draft = { ...draft, revision: 9 };
        return Response.json({ tag: "accepted", operation, session });
      case "lookup":
        return Response.json({ tag: "lookup_result", operation, record: page });
      default: throw new Error("unexpected command");
    }
  }));
  async function deliver() {
    await line.connect((m) => replies.push(m), { drafts: true });
    await line.changed(session);
    // The original page issues both frames in the same turn.
    const save = line.receive({ type: "edit_draft", session_id: session, id: "d", cmid: "edit", text: expanded, content: [] });
    const send = line.receive(activate);
    if (mode === "slow") {
      await started.promise;
      await sleep(20);
      release.resolve();
    }
    await Promise.all([save, send]);
  }
  return { line, deliver, replies, prompts, sequence };
}

for (const mode of ["fast", "slow"] as const)
  test("a skill draft sends its expansion once after a " + mode + " save", async () => {
    const { line, deliver, replies, prompts, sequence } = fixture(mode);
    await deliver();
    expect(prompts).toEqual([{ tag: "prompt", session, operation: "send", draft: { id: "d", revision: 8 }, text: expanded }]);
    expect(sequence).toEqual(["saved", "prompt"]);
    expect(replies.filter((r) => r["type"] === "sync_patch").flatMap((r) => r["confirmed"] ?? [])).toEqual(["edit", "send"]);
    await line.receive(activate);
    expect(prompts).toHaveLength(1);
    line.close();
  });

for (const mode of ["refused", "unknown", "replaced"] as const)
  test("a " + mode + " skill edit cannot activate another version", async () => {
    const { line, deliver, prompts, replies } = fixture(mode);
    await deliver();
    expect(prompts).toEqual([]);
    expect(replies).toContainEqual(matcher(expect.objectContaining({ type: "command_result", cmid: "send", outcome: "rejected" })));
    line.close();
  });
