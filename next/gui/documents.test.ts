import { readObject } from "./fixture/inspect.ts";
import { expect, test } from "bun:test";
import { documentRequest, documents } from "./documents.ts";

test("the document list follows decreasing cursors and preserves the original message", async () => {
  const pages: unknown[] = [];
  const req = new Request("https://fixture.invalid/api/pinned-docs?include_trashed=true");
  const reply = await documents((_, init) => {
    pages.push(readObject(init.body));
    return Promise.resolve(
      Response.json(
        pages.length === 1
          ? { docs: [], before: 12 }
          : {
              docs: [
                {
                  session: "n-one",
                  id: "n-pin-1",
                  first: 2,
                  last: 6,
                  created: 7,
                  title: "Headline",
                  digest: "a".repeat(64),
                },
              ],
            },
      ),
    );
  }, req);
  expect(pages).toEqual([{ trashed: true }, { trashed: true, before: 12 }]);
  expect(await reply.json()).toMatchObject({
    docs: [{ id: "n-pin-1", session_id: "n-one", message_id: "reply-2-6", title: "Headline" }],
  });
  expect(
    (await documents(() => Promise.resolve(Response.json({ docs: [], before: 1 })), req)).status,
  ).toBe(409);
});

import { ReplyRanges } from "./documents.ts";
import type { Call } from "./service.ts";

test("old pin requests resolve only observed assistant chunks and send no caller text", async () => {
  const ranges = new ReplyRanges();
  const doc = {
    session: "n-one",
    id: "n-pin-1",
    first: 2,
    last: 6,
    created: 7,
    title: "Headline",
    digest: "a".repeat(64),
  };
  const sent: unknown[] = [];
  const call: Call = (path, init) => {
    sent.push([path, readObject(init.body)]);
    return Promise.resolve(
      Response.json(path.endsWith("/list") ? { docs: [doc] } : { doc: path.endsWith("/unpin") ? {...doc, unpinned: true} : doc, text: "Stored" }),
    );
  };
  const ask = (path: string, method = "GET", body?: object, enabled = true) =>
    documentRequest(
      new Request("https://fixture.invalid/api/" + path, {
        method,
        ...(body != null ? { body: JSON.stringify(body) } : {}),
      }),
      call,
      { message_pins: enabled },
      ranges,
    );
  const list = "sessions/n-one/pinned-docs";
  const pin = "pinned-docs/n-pin-1";
  const input = { source_kind: "session_message", message_id: "m1" };
  expect((await ask(list, "POST", input))?.ok).toBe(false);
  for (const seq of [6, 2])
    ranges.observe({
      kind: "update",
      session_id: "n-one",
      seq,
      update: {
        sessionUpdate: "agent_message_chunk",
        messageId: "m1",
        content: { type: "text", text: "x" },
      },
    });
  expect((await ask(list, "POST", input, false))?.ok).toBe(false);
  expect((await ask(list, "POST", { ...input, text: "replacement" }))?.ok).toBe(false);
  expect((await ask("sessions/n-two/pinned-docs", "POST", input))?.ok).toBe(false);
  expect(sent).toHaveLength(0);
  expect(await (await ask(list, "POST", input))?.json()).toMatchObject({
    state: "live",
    text: "Stored",
    doc: { message_id: "m1" },
  });
  expect(sent).toEqual([["/v1/pins", { session: "n-one", first: 2, last: 6 }]]);
  expect(await (await ask(list))?.json()).toMatchObject({
    docs: [{ id: doc.id, message_id: "m1" }],
    active_spec_id: null,
  });
  expect(await (await ask(pin))?.json()).toMatchObject({ doc: { message_id: "m1" } });
  expect((await ask(pin + "/reload", "POST"))?.ok).toBe(true);
  expect((await ask(pin, "PATCH", { status: "unpinned", trashed: true }))?.ok).toBe(false);
  expect(await (await ask(pin, "PATCH", { status: "unpinned" }))?.json()).toMatchObject({
    status: "unpinned",
  });
  expect(sent.at(-1)).toEqual(["/v1/pins/unpin", { id: doc.id }]);
  expect(await (await ask(pin, "PATCH", { status: "active" }))?.json()).toMatchObject({ status: "active" });
  expect(sent.at(-1)).toEqual(["/v1/pins/repin", { id: doc.id }]);
  expect((await ask(pin, "DELETE"))?.status).toBe(204);
  expect(sent.at(-1)).toEqual(["/v1/pins/remove", { id: doc.id }]);
});

test("the reader opens the presented snapshot without reinterpreting it as a reply",async()=>{
  const doc={id:"n-pin-test",session:"n-source",first:3,last:3,created:5,digest:"a".repeat(64),title:"Plan",
    presentation:{path:"demo/plan.md",revision:"v1",agent_title:true,summary:"Read",feedback:false}};
  const result=await documentRequest(new Request("https://example.invalid/api/pinned-docs/n-pin-test"),
    async()=>Response.json({doc,text:"# Source"}),{message_pins:true});
  expect(await result?.json()).toMatchObject({text:"# Source",doc:{source_kind:"workspace_file",workspace_path:"demo/plan.md",
    session_id:"n-source",presented_by:"agent",message_id:null,revision_label:"v1",title_source:"agent",summary:"Read"}});
});

test("a person pins a workspace file, without a card in the conversation", async () => {
  const sent: unknown[] = [];
  const ask = (body: object) => documentRequest(
    new Request("https://example.invalid/api/sessions/n-one/pinned-docs", { method: "POST", body: JSON.stringify(body) }),
    async (path, init) => {
      const q = readObject(init.body);
      sent.push([path, q]);
      return Response.json({ text: "# Plan", doc: { id: "n-pin-2", session: "n-one", first: 2 ** 52, last: 2 ** 52, created: 5,
        digest: "a".repeat(64), title: q["title"] ?? q["path"],
        presentation: { path: q["path"], revision: "Snapshot", agent_title: false, feedback: false } } });
    }, { message_pins: true });
  const file = { source_kind: "workspace_file", path: "docs/plan.md" };
  expect(await (await ask(file))?.json()).toMatchObject({ text: "# Plan", doc: { source_kind: "workspace_file",
    workspace_path: "docs/plan.md", presented_by: "human", title_source: "controller", card_id: null, card_event_seq: null } });
  expect(await (await ask({ ...file, title: "Plan" }))?.json()).toMatchObject({ doc: { title: "Plan", title_source: "human" } });
  expect(sent).toEqual([
    ["/v1/pins/file", { session: "n-one", path: "docs/plan.md" }],
    ["/v1/pins/file", { session: "n-one", path: "docs/plan.md", title: "Plan" }],
  ]);
  expect((await ask({ ...file, text: "replacement" }))?.ok).toBe(false);
  expect(sent).toHaveLength(2);
});
