import { table } from "./linkFixture.ts";
import { readObject } from "./fixture/inspect.ts";
import { record } from "../crates/service/contract.generated.ts";
import { Matrix } from "./line.ts";
import { expect, test } from "bun:test";
import { Service } from "./service.ts";

test("a reload that shows text before the list transfers its tail once and rechecks access", async () => {
  for (const change of ["none", "advance", "listed", "refuse", "mutable", "new line"]) {
    const session = "n-reload";
    let last = 50;
    let reads = 0;
    let refused = false;
    const service = new Service(async (path, init) => {
      const body: unknown = readObject(init.body);
      if (!record(body)) throw new Error("body");
      const summary = { session, title: "reload", created_ms: 1, changed_ms: 2, activity: "busy",
        approvals: 0, questions: 0, queued: 0, last, provider: "codex", start: { tag: "ready" } };
      if (body["tag"] === "list") return Response.json({ tag: "listing", sessions: [summary] });
      if (refused) return new Response(null, { status: 403 });
      if (body["tag"] === "history") return Response.json({ tag: "record", summary, items: [] });
      if (path !== "/v1/transcript") throw new Error(path);
      reads++;
      const events = Array.from({ length: 32 }, (_, i) => {
        const position = last - 31 + i;
        const update = change === "mutable" && i === 1
          ? { sessionUpdate: "tool_call", toolCallId: "t", title: "tool" }
          : { sessionUpdate: "agent_message_chunk", content: { type: "text", text: String(position) } };
        return { position, frame: JSON.stringify({ type: "runtime", frame: { type: "worker_event",
          session_id: session, runtime_seq: position, worker_epoch: "one", event: { event: "update", update } } }) };
      });
      return Response.json({ first: 1, last, events });
    });
    const line = new Matrix(service);
    const offers = { link_v2: { ...table, max: 0 } };
    const ready = Promise.withResolvers<void>();
    const listed = Promise.withResolvers<void>();
    line.readable = ready.resolve;
    const connecting = line.connect(() => undefined, offers, [], undefined, listed.promise);
    await ready.promise;
    const read = () => line.bootstrap(session, undefined, undefined, true);
    const early = await read();
    if (change === "listed") last++;
    listed.resolve();
    await connecting;
    if (change === "advance") last++;
    if (change === "refuse") refused = true;
    if (change === "new line") {
      line.close();
      await line.connect(() => undefined, offers);
    }
    line.select(session);
    if (refused) await expect(read()).rejects.toThrow();
    else {
      const first = (body: unknown):unknown => record(body) && Array.isArray(body["messages"]) ? body["messages"][0] : undefined;
      const result: unknown = first(await read());
      expect(result).toBeDefined();
      if (change === "advance" || change === "listed") expect(JSON.stringify(result)).toContain('"seq":51');
      else expect(result).toEqual(first(early));
      expect(reads).toBe(change === "none" ? 1 : 2);
      await read();
      expect(reads).toBe(change === "none" ? 2 : 3);
    }
    line.close();
  }
});
